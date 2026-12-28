# MagType

Local voice dictation: press a key, speak, press it again, and the text appears in the active window. Nothing leaves
the computer.

- **Three engines**: TinyASR (Ukrainian, Russian, English; runs on the processor and has the text ready right after you
  stop), Whisper and Parakeet. The last two use any graphics card through Vulkan and work without one too
- **Settings window**: language, models with downloads, vocabulary, replacements, light and dark theme
- **Tray icon**: shows when it listens and when it recognizes; switches the language and the model
- **Vocabulary**: names and terms the model should know
- **Replacements**: fix the words a model keeps mishearing

Linux only for now, Wayland and X11. Windows and macOS come next: [plan and decisions](docs/RUST_PORT.md) (in
Ukrainian). The earlier Python version is in the branch `python`.

## Installation

### NixOS / Nix

```nix
inputs.magtype.url = "github:OleksandrCEO/MagType";

# in the system configuration
imports = [ inputs.magtype.nixosModules.default ];
services.magtype.enable = true;
programs.ydotool.enable = true; # presses Ctrl+V on Wayland; add your user to the group ydotool
```

Or without installing: `nix run github:OleksandrCEO/MagType`

The package needs a processor with AVX2: Intel since 2013, AMD since 2015.

### From source

You need Rust 1.95 or newer, cmake, pkg-config, a C++ compiler, glslc (shaderc), the headers of Vulkan, SPIR-V, ALSA
and fontconfig, and at run time `wl-copy` and `ydotool` (Wayland) or `xclip` and `xdotool` (X11).

First build TinyASR from a clone of [its repository](https://github.com/dkaraush/tinyasr), the revision named in
[flake.nix](flake.nix), and point `MAGTYPE_TINYASR_DIR` to the result. The build writes this path into the program, so
the folder has to stay where it is:

```bash
rustc --edition 2024 --crate-name tinyasr --crate-type cdylib --cfg 'feature="std"' --cfg 'feature="c-api"' -C opt-level=3 -C codegen-units=1 -C panic=abort -o models/libtinyasr.so src/lib.rs
gunzip -k models/en-ru-uk.tzf.gz models/silero_vad.onnx.gz
export MAGTYPE_TINYASR_DIR="$PWD/models"
```

Then, in this repository: `cargo build --release`

`ydotool` needs its daemon `ydotoold` running and access to its socket.

## Usage

| Command | What it does |
|---|---|
| `magtype` | starts MagType: the icon in the tray |
| `magtype --toggle` | starts or stops a dictation |
| `magtype settings` | opens the settings window; the launcher in the application menu does the same |
| `magtype transcribe FILE` | prints the text of an audio or video file |

Give `magtype --toggle` a hotkey in the settings of your desktop. In Hyprland:

```
bind = , F9, exec, magtype --toggle
```

## Configuration

Everything is in the settings window. The files behind it are in `~/.config/magtype` and can be edited by hand; the
window keeps comments and the order of lines.

**vocabulary.txt**: terms separated by commas or lines, the most important first. Lines starting with `#` are comments.
Whisper Turbo UA ignores the vocabulary: use replacements. [Example](vocabulary.txt)

**replacements.txt**: what to write, then what a model writes instead. [Example](replacements.txt)

```
Claude Code: клуткод, клодкод, клод код
YouTube: ютуб, ютубі
```

Replacements fix the finished text, so they work with every model. A variant matches whole words only, in any letter
case: list the inflected forms too.

**Models** lie in `/var/lib/magtype/models`, shared by all users, or in `~/.cache/magtype/models`. Downloads come from
Hugging Face, are pinned to a revision and checked against a sha256.

## Troubleshooting

- **The text is not pasted**: it is in the clipboard. Check that `ydotoold` runs and that your user may use its socket.
- **Something failed**: the reason is in the tooltip of the tray icon and in the settings window.
- **The first start of a Whisper model takes more than 10 seconds**: the graphics driver compiles its shaders. It
  happens once after an update of the driver or of MagType.

## Development

`nix develop` or direnv gives everything needed.

```bash
cargo test
cargo clippy --all-targets -- -D warnings
cargo fmt --check
```

## License

[GPL-3.0-or-later](LICENSE). The fonts Inter and Geist Mono: [SIL Open Font License](ui/fonts).
