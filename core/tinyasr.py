"""
TinyASR speech recognition (https://github.com/dkaraush/tinyasr) through its C API. Runs on the CPU.

MAGTYPE_TINYASR_DIR points to a directory with libtinyasr.so, en-ru-uk.tzf and silero_vad.onnx
(the Nix package sets it; README.md explains how to build one by hand).
"""

import ctypes as ct
import json
import os
from pathlib import Path
from typing import Iterable

import numpy as np

ERR_SIZE: int = 512
MAX_THREADS: int = 4  # upstream measured no gain from more
LOW_CPU: int = 1  # fewer passes over unfinished text, which nobody sees here anyway


class TinyAsr:
    """Loads the en-ru-uk model once and transcribes 16 kHz mono speech while it is being spoken."""

    def __init__(self) -> None:
        directory = os.environ.get("MAGTYPE_TINYASR_DIR")
        if not directory:
            raise RuntimeError("MAGTYPE_TINYASR_DIR is not set, see TinyASR in README.md")
        root = Path(directory)

        self._lib = ct.CDLL(str(root / "libtinyasr.so"))
        self._declare_api()

        err = ct.create_string_buffer(ERR_SIZE)
        model, vad = (str(root / name).encode() for name in ("en-ru-uk.tzf", "silero_vad.onnx"))
        self._models: int = self._checked(self._lib.tinyasr_load_file(model, vad, err, ERR_SIZE), err)
        self._lib.tinyasr_set_threads(self._models, min(MAX_THREADS, os.cpu_count() or 1))

    def __del__(self) -> None:
        if models := getattr(self, "_models", None):  # unset when loading failed
            self._lib.tinyasr_free(models)

    def _declare_api(self) -> None:
        ptr, text, size = ct.c_void_p, ct.c_char_p, ct.c_size_t
        for name, restype, argtypes in (
            ("tinyasr_load_file", ptr, [text, text, text, size]),
            ("tinyasr_free", None, [ptr]),
            ("tinyasr_set_threads", None, [ptr, ct.c_uint32]),
            ("tinyasr_session_new", ptr, [ptr, text, ptr, ct.c_uint32, ct.c_int, text, size]),
            ("tinyasr_session_set_context", None, [ptr, text, text, text, ct.c_float]),
            ("tinyasr_session_push", text, [ptr, ct.POINTER(ct.c_float), size]),
            ("tinyasr_session_finish", text, [ptr]),
            ("tinyasr_session_free", None, [ptr]),
        ):
            function = getattr(self._lib, name)
            function.restype, function.argtypes = restype, argtypes

    @staticmethod
    def _checked(handle: int | None, err: ct.Array) -> int:
        if not handle:
            raise RuntimeError(f"TinyASR: {err.value.decode(errors='replace')}")
        return handle

    def transcribe(self, chunks: Iterable[np.ndarray], lang: str, vocabulary: str = "") -> str:
        """chunks: float32 in [-1, 1], recognized as they arrive; lang: en, ru or uk; vocabulary: terms to prefer."""
        err = ct.create_string_buffer(ERR_SIZE)
        # Zeros here and below: the library's default beam width and context score
        session = self._checked(
            self._lib.tinyasr_session_new(self._models, lang.encode(), None, 0, LOW_CPU, err, ERR_SIZE), err)
        try:
            self._lib.tinyasr_session_set_context(session, None, vocabulary.encode(), None, 0.0)
            text = ""
            for chunk in chunks:
                pcm = np.ascontiguousarray(chunk, dtype=np.float32)
                text += self._committed(
                    self._lib.tinyasr_session_push(session, pcm.ctypes.data_as(ct.POINTER(ct.c_float)), pcm.size))
            return (text + self._committed(self._lib.tinyasr_session_finish(session))).strip()
        finally:
            self._lib.tinyasr_session_free(session)

    @staticmethod
    def _committed(events: bytes) -> str:
        """Final words of a push; the other events describe text that may still change."""
        return "".join(
            word["text"] if word.get("join") else f" {word['text']}"  # "join": written without a space before it
            for event in json.loads(events) if event["type"] == "commit" for word in event["words"])
