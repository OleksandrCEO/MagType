import os
import queue
import sys
import socket
import threading
import argparse
import signal
import traceback
from pathlib import Path

from core.clipboard import ClipboardController
from core.engines import DEFAULT_MODEL, TINYASR, TINYASR_LANGS, available_models, load_engine
from core.icons import IconManager
from core.replacements import apply_replacements

# --- Constants ---
AUDIO_SAMPLE_RATE = 16000

# Get XDG_RUNTIME_DIR provided by the OS (e.g., /run/user/1000)
# Fallback to /tmp with UID if the variable is missing for some reason
runtime_dir = os.environ.get("XDG_RUNTIME_DIR", f"/tmp/magtype-run-{os.getuid()}")

# Create an isolated subdirectory for our app's runtime files
socket_dir = Path(runtime_dir) / "magtype"
socket_dir.mkdir(parents=True, exist_ok=True)

# Final socket path (e.g., /run/user/1000/magtype/daemon.sock)
SOCKET_PATH = str(socket_dir / "daemon.sock")

class TrayIconManager:
    """Manages the system tray icon and the language and model menus."""

    def __init__(self, config: argparse.Namespace):
        from PyQt6.QtWidgets import QApplication, QSystemTrayIcon, QMenu
        from PyQt6.QtGui import QIcon
        from PyQt6.QtCore import QTimer, QObject, pyqtSignal

        self.config = config
        self.app = QApplication.instance() or QApplication(sys.argv)
        self.app.setQuitOnLastWindowClosed(False)

        # Worker threads (socket server, transcription) must not touch Qt widgets directly.
        # Route every state change through a queued signal so setIcon() runs in the GUI thread.
        class _StateBridge(QObject):
            state_changed = pyqtSignal(str)
            model_switched = pyqtSignal()

        self._bridge = _StateBridge()
        self._bridge.state_changed.connect(self._apply_state)
        self._bridge.model_switched.connect(self._sync_menus)
        self.on_model_selected = None  # set by the daemon

        # Qt sets LC_ALL from the system locale (e.g. uk_UA.UTF-8 -> decimal comma),
        # which breaks C libraries that parse numbers locale-aware (PyAV/ffmpeg).
        # Force numeric locale back to C, leaving text/messages untouched.
        import locale
        locale.setlocale(locale.LC_NUMERIC, "C")

        # Wake up Python interpreter to handle SIGINT
        self.timer = QTimer()
        self.timer.start(500)
        self.timer.timeout.connect(lambda: None)

        # Cross-platform icon management
        self.icon_manager = IconManager()
        icon_paths = self.icon_manager.get_all_icons()

        self.icons = {name: QIcon(path) for name, path in icon_paths.items()}

        self.tray = QSystemTrayIcon()
        self._apply_state("idle")
        self.app.styleHints().colorSchemeChanged.connect(lambda _: self._apply_state(self.state))
        self.menu = QMenu()

        # None means Auto
        languages = [("Auto detect", None), ("Ukrainian", "uk"), ("Russian", "ru"), ("English", "en")]
        self.lang_group = self._add_choice_menu("Language", languages, self._on_lang_changed)
        self.model_group = self._add_choice_menu("Model", available_models(self.config.model), self._on_model_changed)
        self._sync_menus()

        self.menu.addSeparator()
        exit_action = self.menu.addAction("Exit MagType")
        exit_action.triggered.connect(self.stop_all)

        self.tray.setContextMenu(self.menu)
        self.tray.show()

    def _add_choice_menu(self, title: str, choices: list, on_changed):
        """Adds a submenu where exactly one of the (label, value) choices is checked."""
        from PyQt6.QtGui import QAction, QActionGroup

        submenu = self.menu.addMenu(title)
        group = QActionGroup(submenu)
        group.setExclusive(True)

        for label, value in choices:
            action = QAction(label, submenu)
            action.setCheckable(True)
            action.setData(value)
            action.triggered.connect(on_changed)
            group.addAction(action)
            submenu.addAction(action)

        return group

    def _sync_menus(self):
        """Shows the language and model in use. Runs in the GUI thread."""
        for group, current in ((self.lang_group, self.config.lang), (self.model_group, self.config.model)):
            for action in group.actions():
                action.setChecked(action.data() == current)

        for action in self.lang_group.actions():  # TinyASR recognizes one given language, never guesses it
            action.setEnabled(self.config.model != TINYASR or action.data() in TINYASR_LANGS)
        self.model_group.setEnabled(True)

    def _on_model_changed(self):
        self.model_group.setEnabled(False)  # one switch at a time, _sync_menus() enables it back
        self.on_model_selected(self.model_group.checkedAction().data())

    def model_switched(self):
        self._bridge.model_switched.emit()

    def _on_lang_changed(self):
        """Updates the daemon config when a user selects a language in the UI."""
        action = self.lang_group.checkedAction()
        new_lang = action.data()
        self.config.lang = new_lang
        status = new_lang if new_lang else "Auto-detect"
        print(f"[UI] Language switched to: {status}")

    def _apply_state(self, state: str):
        """Runs in the GUI thread via the queued state_changed signal."""
        from PyQt6.QtCore import Qt

        self.state = state
        dark = self.app.styleHints().colorScheme() == Qt.ColorScheme.Dark
        self.tray.setIcon(self.icons["idle-dark" if state == "idle" and dark else state])

    def set_state_idle(self):
        self._bridge.state_changed.emit("idle")

    def set_state_listening(self):
        self._bridge.state_changed.emit("listening")

    def set_state_transcribing(self):
        self._bridge.state_changed.emit("transcribing")

    def stop_all(self):
        if os.path.exists(SOCKET_PATH):
            os.remove(SOCKET_PATH)
        os._exit(0)

    def run(self):
        self.app.exec()


class AudioRecorder:
    """Handles audio capture."""

    def __init__(self, sample_rate: int = AUDIO_SAMPLE_RATE):
        import sounddevice as sd
        self.sd = sd
        self.sample_rate = sample_rate
        self.is_recording = False
        self.chunks = queue.SimpleQueue()
        self.stream = None

    def _callback(self, indata, frames, time, status):
        if self.is_recording:
            self.chunks.put(indata[:, 0].copy())

    def start(self):
        """Starts recording. Returns an iterator over the audio that ends after stop()."""
        self.chunks = queue.SimpleQueue()
        self.is_recording = True
        self.stream = self.sd.InputStream(samplerate=self.sample_rate, channels=1, callback=self._callback)
        self.stream.start()
        return self._read(self.chunks)

    @staticmethod
    def _read(chunks: queue.SimpleQueue):
        while (chunk := chunks.get()) is not None:
            yield chunk

    def stop(self):
        self.is_recording = False
        try:
            self.stream.stop()
            self.stream.close()
        finally:  # even if the microphone is gone, the text so far must not hang
            self.chunks.put(None)


class MagTypeDaemon:
    """Daemon process managing models and IPC."""

    def __init__(self, config: argparse.Namespace, tray_manager: TrayIconManager):
        self.recorder = AudioRecorder()
        self.clipboard = ClipboardController()
        self.tray = tray_manager
        self.config = config
        self.is_recording_state = False

        config_dir = Path.home() / ".config" / "magtype"
        self.replacements_file = config_dir / "replacements.txt"
        self.vocab_file = config_dir / "vocabulary.txt"
        self.vocabulary = self._load_vocabulary()

        self.launch_model = config.model
        self.engine = self._load_engine(config.model)
        self.tray.on_model_selected = self.switch_model

    def _load_engine(self, model: str):
        # --no-timestamps describes the --model it came with. For the rest: a local directory is a converted
        # fine-tune (e.g. turbo-uk), and those get the mode that is safe for all of them.
        no_timestamps = self.config.no_timestamps if model == self.launch_model else os.path.isdir(model)
        return load_engine(model, self.config.device, no_timestamps)

    def switch_model(self, model: str):
        """Loads the model in the background. The current one keeps working until then, or if loading fails."""
        threading.Thread(target=self._switch_model, args=(model,), daemon=True).start()

    def _switch_model(self, model: str):
        if model != self.config.model:
            self.tray.set_state_transcribing()
            try:
                engine = self._load_engine(model)
                if model == TINYASR and self.config.lang not in TINYASR_LANGS:
                    self.config.lang = TINYASR_LANGS[0]  # before the swap: a dictation may start at any moment
                self.engine, self.config.model = engine, model
                print(f"[UI] Model switched to: {model}")
            except Exception as e:
                print(f"Error: could not load {model}, keeping {self.config.model}: {e}")
                traceback.print_exc()
            self._show_resting_state()
        self.tray.model_switched()

    def _show_resting_state(self):
        """The icon after background work: a recording may be running meanwhile."""
        if self.is_recording_state:
            self.tray.set_state_listening()
        else:
            self.tray.set_state_idle()

    def _load_vocabulary(self) -> str:
        return self.vocab_file.read_text(encoding="utf-8").replace("\n", ", ") if self.vocab_file.exists() else ""

    def handle_toggle(self):
        if not self.is_recording_state:
            chunks = self.recorder.start()  # first: without a microphone nothing else changes
            self.is_recording_state = True
            self.tray.set_state_listening()
            threading.Thread(target=self._transcribe, args=(chunks,), daemon=True).start()
        else:
            self.is_recording_state = False
            self.tray.set_state_transcribing()
            self.recorder.stop()

    def _transcribe(self, chunks):
        """Runs from the start of a recording until its text is pasted."""
        try:
            text = self.engine.transcribe(chunks, self.config.lang, self.vocabulary)
            if text:
                self.clipboard.paste_text(apply_replacements(text, self.replacements_file) + " ")
        except Exception as e:
            print(f"Error: {e}")
            traceback.print_exc()
        finally:
            for _ in chunks:  # a failed engine leaves the rest: the icon changes only after the user stops
                pass
            self.vocabulary = self._load_vocabulary()
            self._show_resting_state()

    def start_socket_server(self):
        if os.path.exists(SOCKET_PATH): os.remove(SOCKET_PATH)
        server = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        server.bind(SOCKET_PATH)
        server.listen(5)
        print("Ready, waiting for --toggle")
        while True:
            try:
                conn, _ = server.accept()
                if conn.recv(1024).decode('utf-8') == "TOGGLE":
                    self.handle_toggle()
                conn.close()
            except Exception as e:
                print(f"[socket] Failed to handle connection: {e}")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description="MagType - Local AI Dictation")
    parser.add_argument("--daemon", action="store_true")
    parser.add_argument("--toggle", action="store_true")
    # Default is None for Auto-detection
    parser.add_argument("--lang", type=str, default=None, help="Force language (uk, en). Default: Auto")
    parser.add_argument("--model", type=str, default=DEFAULT_MODEL,
                        help=f"Whisper model name or path, or '{TINYASR}' (CPU, needs --lang)")
    parser.add_argument("--device", type=str, default="cuda")
    parser.add_argument("--no-timestamps", action="store_true",
                        help="For models trained without timestamps/prompts (e.g. turbo-uk); skips vocabulary")

    args = parser.parse_args()

    if args.daemon:
        if args.model == TINYASR and args.lang not in TINYASR_LANGS:
            parser.error(f"--model {TINYASR} needs --lang, one of: {', '.join(TINYASR_LANGS)}")
        signal.signal(signal.SIGINT, lambda s, f: os._exit(0))
        tray = TrayIconManager(args)
        daemon = MagTypeDaemon(args, tray)
        threading.Thread(target=daemon.start_socket_server, daemon=True).start()
        tray.run()
    elif args.toggle:
        if not os.path.exists(SOCKET_PATH):
            print(f"[toggle] Daemon socket not found at {SOCKET_PATH}. Is the daemon running?")
            sys.exit(1)
        try:
            client = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
            client.connect(SOCKET_PATH)
            client.sendall(b"TOGGLE")
            client.close()
        except OSError as e:
            print(f"[toggle] Failed to reach daemon: {e}")
            sys.exit(1)
    else:
        parser.print_help()