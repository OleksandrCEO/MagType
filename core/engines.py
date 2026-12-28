"""
Speech engines behind one call: engine.transcribe(chunks, lang, vocabulary) -> text.

`chunks` yields 16 kHz mono float32 pieces while the user speaks and ends when recording stops. An engine may work
on them as they come (TinyASR) or wait for the whole recording (Whisper).

Heavy imports stay inside the functions, so that `--toggle` starts instantly.
"""

import os
from pathlib import Path
from typing import TYPE_CHECKING, Iterable, Optional, Protocol

if TYPE_CHECKING:
    import numpy as np

SHARED_MODEL_DIR = "/var/lib/magtype/models"
USER_MODEL_DIR = os.path.expanduser("~/.cache/magtype/models")

DEFAULT_MODEL = "large-v3-turbo"
TINYASR = "tinyasr"  # model name that selects TinyASR instead of Whisper
TINYASR_LANGS = ("uk", "ru", "en")

MODEL_LABELS = {  # menu names; any other local model shows its directory name
    DEFAULT_MODEL: "Whisper Large Turbo",
    "whisper-large-v3-turbo-uk-ct2": "Whisper Turbo UA",
    TINYASR: "TinyASR",
}


class Engine(Protocol):
    def transcribe(self, chunks: Iterable["np.ndarray"], lang: Optional[str], vocabulary: str) -> str: ...


class WhisperEngine:
    """Any Whisper model faster-whisper can load, by name or by path."""

    def __init__(self, model: str, device: str, no_timestamps: bool) -> None:
        from faster_whisper import WhisperModel

        self.no_timestamps = no_timestamps

        try:
            os.makedirs(SHARED_MODEL_DIR, exist_ok=True)
            download_dir = SHARED_MODEL_DIR

        except PermissionError:
            print(f"[!] No permission to write to {SHARED_MODEL_DIR}. Using local cache.")
            os.makedirs(USER_MODEL_DIR, exist_ok=True)
            download_dir = USER_MODEL_DIR

        self.model = WhisperModel(
            model,
            device=device,
            # int8 weights + fp16 compute: ~half the VRAM of float16, near-identical accuracy
            compute_type="int8_float16" if device == "cuda" else "int8",
            download_root=download_dir
        )

    def transcribe(self, chunks: Iterable["np.ndarray"], lang: Optional[str], vocabulary: str) -> str:
        import numpy as np

        recording = list(chunks)
        if not recording:
            return ""

        # language=None triggers auto-detection in faster-whisper
        segments, info = self.model.transcribe(
            # A raw 16kHz float32 array skips the PyAV/ffmpeg decode path,
            # whose resampler breaks under a decimal-comma locale.
            np.concatenate(recording),
            beam_size=5,
            language=lang,
            # fine-tunes trained on bare <|notimestamps|> labels lose text and loop on timestamps or any prompt
            initial_prompt=None if self.no_timestamps else vocabulary or None,
            without_timestamps=self.no_timestamps,
            condition_on_previous_text=not self.no_timestamps
        )

        if lang is None:
            print(f"[AI] Detected language: {info.language} ({info.language_probability:.2f})")

        return " ".join([s.text.strip() for s in segments]).strip()


def load_engine(model: str, device: str, no_timestamps: bool) -> Engine:
    if model == TINYASR:
        from core.tinyasr import TinyAsr
        print("Initializing TinyASR on cpu...")
        return TinyAsr()

    print(f"Initializing Whisper ({model}) on {device}...")
    return WhisperEngine(model, device, no_timestamps)


def available_models(current: str) -> list[tuple[str, str]]:
    """(label, model) pairs for the menu: the default, the current one, converted local models, TinyASR."""
    models = [DEFAULT_MODEL, current]
    for directory in (SHARED_MODEL_DIR, USER_MODEL_DIR):
        models += sorted(str(path.parent) for path in Path(directory).glob("*/model.bin"))
    if os.environ.get("MAGTYPE_TINYASR_DIR"):
        models.append(TINYASR)
    names = ((Path(model).name, model) for model in dict.fromkeys(models))
    return [(MODEL_LABELS.get(name, name), model) for name, model in names]
