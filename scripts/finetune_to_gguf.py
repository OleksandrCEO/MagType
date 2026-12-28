"""Turns a fine-tuned Whisper (Hugging Face safetensors, float32) into a GGUF for transcribe.cpp.

A fine-tune keeps the architecture and the tokenizer of its base, so the base model's GGUF is the template: its weights
are replaced, everything else stays. Needs only numpy; transcribe.cpp's own converter needs torch and a built quantizer.

    python scripts/finetune_to_gguf.py BASE-Q8_0.gguf model.safetensors OUT.gguf --name NAME --repo OWNER/REPO
"""

import argparse
import json
import re
import struct
from pathlib import Path
from typing import Any, BinaryIO

import numpy as np

ALIGNMENT: int = 32  # GGUF's default; the template must not set another
F32, Q8_0 = 0, 8  # ggml tensor types
STRING, ARRAY = 8, 9  # GGUF value types
SCALARS: dict[int, str] = {0: "B", 1: "b", 2: "H", 3: "h", 4: "I", 5: "i", 6: "f", 7: "?", 10: "Q", 11: "q", 12: "d"}

HF_NAMES: tuple[tuple[str, str], ...] = (  # GGUF name to Hugging Face name, applied in order
    (r"^enc\.", "model.encoder."),
    (r"^dec\.", "model.decoder."),
    (r"\.conv\.0\.", ".conv1."),
    (r"\.conv\.1\.", ".conv2."),
    (r"\.token_embd\.", ".embed_tokens."),
    (r"\.pos_emb\.", ".embed_positions."),
    (r"([er])\.final_norm\.", r"\1.layer_norm."),
    (r"\.blocks\.", ".layers."),
    (r"\.norm_(attn|self)\.", ".self_attn_layer_norm."),
    (r"\.norm_cross\.", ".encoder_attn_layer_norm."),
    (r"\.norm_ffn\.", ".final_layer_norm."),
    (r"\.(attn|self_attn)\.([qkv])\.", r".self_attn.\2_proj."),
    (r"\.(attn|self_attn)\.out\.", ".self_attn.out_proj."),
    (r"\.cross_attn\.([qkv])\.", r".encoder_attn.\1_proj."),
    (r"\.cross_attn\.out\.", ".encoder_attn.out_proj."),
    (r"\.ffn\.", "."),
)


def hf_name(name: str) -> str:
    for pattern, replacement in HF_NAMES:
        name = re.sub(pattern, replacement, name)
    return name


def read(file: BinaryIO, form: str) -> Any:
    return struct.unpack(f"<{form}", file.read(struct.calcsize(f"<{form}")))[0]


def read_string(file: BinaryIO) -> str:
    return file.read(read(file, "Q")).decode()


def write_string(text: str) -> bytes:
    return struct.pack("<Q", len(text.encode())) + text.encode()


def skip_value(file: BinaryIO, kind: int) -> None:
    if kind == STRING:
        read_string(file)
    elif kind == ARRAY:
        item, count = read(file, "I"), read(file, "Q")
        for _ in range(count):
            skip_value(file, item)
    else:
        read(file, SCALARS[kind])


def read_template(file: BinaryIO, renamed: dict[str, str]) -> tuple[bytes, list[tuple[str, list[int], int, int]], int]:
    """The header with `renamed` metadata replaced; the tensors as (name, dims, type, offset); where the data starts."""
    if file.read(4) != b"GGUF" or read(file, "I") != 3:
        raise SystemExit("the template is not a GGUF v3 file")
    tensor_count, value_count = read(file, "Q"), read(file, "Q")
    header = b"GGUF" + struct.pack("<IQQ", 3, tensor_count, value_count)
    for _ in range(value_count):
        start = file.tell()
        key, kind = read_string(file), read(file, "I")
        if key == "general.alignment":
            raise SystemExit("templates with their own alignment are not supported")
        skip_value(file, kind)
        end = file.tell()
        file.seek(start)
        entry = file.read(end - start)
        if key in renamed:
            entry = write_string(key) + struct.pack("<I", STRING) + write_string(renamed[key])
        header += entry
    start = file.tell()
    tensors = []
    for _ in range(tensor_count):
        name = read_string(file)
        dims = [read(file, "Q") for _ in range(read(file, "I"))]
        tensors.append((name, dims, read(file, "I"), read(file, "Q")))
    end = file.tell()
    file.seek(start)
    header += file.read(end - start)
    return header + bytes(-len(header) % ALIGNMENT), tensors, end + -end % ALIGNMENT


def quantize(weights: np.ndarray) -> bytes:
    """ggml's quantize_row_q8_0_ref: blocks of 32 values as one float16 scale and 32 int8."""
    blocks = weights.reshape(-1, 32)
    scale = np.abs(blocks).max(axis=1, keepdims=True) / np.float32(127)
    inverse = np.divide(np.float32(1), scale, out=np.zeros_like(scale), where=scale != 0)
    scaled = blocks * inverse
    whole = np.trunc(scaled)
    rounded = whole + np.sign(scaled) * (np.abs(scaled - whole) >= 0.5)  # halves away from zero, as C's roundf
    packed = np.empty(len(blocks), dtype=[("scale", "<f2"), ("values", "i1", 32)])
    packed["scale"], packed["values"] = scale[:, 0], rounded
    return packed.tobytes()


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("template", type=Path)
    parser.add_argument("safetensors", type=Path)
    parser.add_argument("out", type=Path)
    parser.add_argument("--name", required=True)
    parser.add_argument("--repo", required=True, help="the fine-tune's OWNER/NAME on Hugging Face")
    args = parser.parse_args()

    owner = args.repo.split("/")[0]
    renamed = {"general.name": args.name, "general.author": owner, "general.organization": owner,
               "general.repo_url": f"https://huggingface.co/{args.repo}"}

    with args.safetensors.open("rb") as file:
        header_size = read(file, "Q")
        weights = json.loads(file.read(header_size))
    weights.pop("__metadata__", None)
    data = np.memmap(args.safetensors, mode="r", offset=8 + header_size)

    unchanged = 0
    with args.template.open("rb") as template, args.out.open("xb") as out:
        header, tensors, data_start = read_template(template, renamed)
        out.write(header)
        for name, dims, kind, offset in tensors:
            count = int(np.prod(dims))
            size = {F32: count * 4, Q8_0: count // 32 * 34}[kind]
            template.seek(data_start + offset)
            original = template.read(size)
            if name.startswith("frontend."):  # the mel filters, not a weight
                content = original
            else:
                source = weights.pop(hf_name(name))
                if source["dtype"] != "F32" or source["shape"] != dims[::-1]:
                    raise SystemExit(f"{name}: {source['dtype']} {source['shape']} does not fit {dims[::-1]}")
                values = data[slice(*source["data_offsets"])].view("<f4")
                content = quantize(values) if kind == Q8_0 else values.tobytes()
            unchanged += content == original
            out.write(bytes(len(header) + offset - out.tell()) + content)
        out.write(bytes(-out.tell() % ALIGNMENT))
    if weights:
        raise SystemExit(f"the template has no place for {sorted(weights)}")
    print(f"{args.out}: {len(tensors)} tensors, {unchanged} the same as in the template")


if __name__ == "__main__":
    main()
