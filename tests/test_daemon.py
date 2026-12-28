"""The daemon without a microphone and models. Run: python -m unittest discover tests"""

import argparse
import os
import sys
import time
import unittest
from pathlib import Path
from unittest import mock

import numpy as np

os.environ["QT_QPA_PLATFORM"] = "offscreen"
sys.path.insert(0, str(Path(__file__).resolve().parent.parent))

import main  # noqa: E402
from core.engines import DEFAULT_MODEL, TINYASR  # noqa: E402


class DaemonTest(unittest.TestCase):
    def setUp(self) -> None:
        self.loaded: list[tuple[str, bool]] = []
        for patch in (
            mock.patch.dict(os.environ, {"MAGTYPE_TINYASR_DIR": "/unused"}),
            mock.patch.object(main, "load_engine", self.load),
            mock.patch.object(main, "AudioRecorder"),
            mock.patch.object(main, "ClipboardController"),
        ):
            patch.start()
            self.addCleanup(patch.stop)
        config = argparse.Namespace(lang=None, model=DEFAULT_MODEL, device="cpu", no_timestamps=False)
        self.tray = main.TrayIconManager(config)
        self.daemon = main.MagTypeDaemon(config, self.tray)

    def load(self, model: str, device: str, no_timestamps: bool) -> str:
        if model == "broken":
            raise RuntimeError("no such model")
        self.loaded.append((model, no_timestamps))
        return f"engine {model}"

    def pick(self, model: str) -> None:
        next(a for a in self.tray.model_group.actions() if a.data() == model).trigger()
        deadline = time.monotonic() + 5
        while not self.tray.model_group.isEnabled() and time.monotonic() < deadline:
            self.tray.app.processEvents()
        self.assertTrue(self.tray.model_group.isEnabled())

    def test_tinyasr_needs_a_language(self) -> None:
        self.pick(TINYASR)
        self.assertEqual(self.daemon.engine, "engine tinyasr")
        self.assertEqual(self.tray.lang_group.checkedAction().data(), "uk")
        self.assertFalse(self.tray.lang_group.actions()[0].isEnabled())  # Auto detect

        self.pick(DEFAULT_MODEL)
        self.assertTrue(self.tray.lang_group.actions()[0].isEnabled())

    def test_failed_load_keeps_the_current_model(self) -> None:
        self.tray.model_group.actions()[-1].setData("broken")
        with mock.patch("traceback.print_exc"):
            self.pick("broken")
        self.assertEqual(self.daemon.engine, f"engine {DEFAULT_MODEL}")
        self.assertEqual(self.tray.model_group.checkedAction().data(), DEFAULT_MODEL)

    def test_local_models_skip_timestamps(self) -> None:
        directory = str(Path(__file__).parent)
        self.daemon._load_engine(directory)
        self.assertEqual(self.loaded, [(DEFAULT_MODEL, False), (directory, True)])

    def test_model_labels(self) -> None:
        labels = [action.text() for action in self.tray.model_group.actions()]
        self.assertEqual((labels[0], labels[-1]), ("Whisper Large Turbo", "TinyASR"))

    def test_idle_icon_follows_the_theme(self) -> None:
        from PyQt6.QtCore import Qt

        dark, light = Qt.ColorScheme.Dark, Qt.ColorScheme.Light
        cases = ((dark, "idle", "idle-dark"), (light, "idle", "idle"), (dark, "listening", "listening"))
        for scheme, state, icon in cases:
            # The offscreen platform has no themes to switch
            with mock.patch.object(self.tray, "app") as app, mock.patch.object(self.tray, "tray") as tray:
                app.styleHints.return_value.colorScheme.return_value = scheme
                self.tray._apply_state(state)
            tray.setIcon.assert_called_once_with(self.tray.icons[icon])

    def test_failed_engine_waits_for_stop(self) -> None:
        self.daemon.engine = mock.Mock(**{"transcribe.side_effect": RuntimeError("engine died")})
        chunks = iter([b"left", b"over"])
        with mock.patch("traceback.print_exc"):
            self.daemon._transcribe(chunks)
        self.assertIsNone(next(chunks, None))
        self.daemon.clipboard.paste_text.assert_not_called()


class AudioRecorderTest(unittest.TestCase):
    def test_chunks_end_after_stop(self) -> None:
        with mock.patch("sounddevice.InputStream") as stream:
            recorder = main.AudioRecorder()
            chunks = recorder.start()
            for value in (0.1, 0.2):
                recorder._callback(np.full((4, 1), value, dtype=np.float32), 4, None, None)
            stream.return_value.stop.side_effect = OSError("microphone unplugged")
            with self.assertRaises(OSError):
                recorder.stop()
        self.assertEqual([chunk.shape for chunk in chunks], [(4,), (4,)])


if __name__ == "__main__":
    unittest.main()
