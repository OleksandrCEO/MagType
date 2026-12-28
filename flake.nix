{
  description = "MagType - Local AI Dictation";

  inputs = {
    nixpkgs.url = "github:nixos/nixpkgs/nixos-26.05";
  };

  outputs = { self, nixpkgs }:
    let
      system = "x86_64-linux";
      pkgs = import nixpkgs {
        inherit system;
        config = {
          allowUnfree = true;
          # This global flag tells Nix to build/fetch packages with CUDA support
          # cudaSupport = true;
        };
        overlays = [
          (final: prev: {
            ctranslate2 = prev.ctranslate2.override {
              withCUDA = true;
              withCuDNN = true;
            };
          })
        ];
      };

      # Essential runtime libraries
      runtimeLibs = with pkgs; [
        stdenv.cc.cc.lib
        zlib
        glib
        libGL
        libxkbcommon
        fontconfig
        freetype
        wayland
        qt6.qtbase
        qt6.qtsvg
        qt6.qtwayland
        portaudio
        libsndfile
        # Specific CUDA packages required at runtime
        cudaPackages.cudatoolkit
        cudaPackages.cudnn
        cudaPackages.libcublas
      ];

      # Python environment
      pythonEnv = pkgs.python3.withPackages (ps: with ps; [
        pyqt6
        numpy
        sounddevice
        soundfile
        faster-whisper
      ]);

      binPath = with pkgs; [
        wl-clipboard
        ydotool
        libnotify
        ffmpeg
      ];

      # What the Rust version is built with. transcribe-cpp builds its C++ with cmake, its Vulkan backend with glslc
      rustTools = with pkgs; [ cmake shaderc pkg-config ];
      rustLibs = with pkgs; [
        spirv-headers
        vulkan-headers
        vulkan-loader
        alsa-lib # the microphone
      ] ++ windowLibs;
      windowLibs = with pkgs; [
        fontconfig
        libxkbcommon
        wayland
        libx11
        libxcursor
        libxi
        libxrandr
        libxcb
      ];

      # Second speech engine (--model tinyasr): shared library plus the en-ru-uk model.
      # Upstream has no Cargo.lock and builds only a static library, but it has no dependencies either,
      # so plain rustc is enough. The sparse checkout skips ~1.3 GB of other languages.
      tinyasr = pkgs.stdenv.mkDerivation {
        pname = "tinyasr";
        version = "0.1.0-unstable-2026-12-23";

        src = pkgs.fetchFromGitHub {
          owner = "dkaraush";
          repo = "tinyasr";
          rev = "39021c5372df3d311c9968583c60331e03ab097b";
          sparseCheckout = [
            "/src"
            "/LICENSE"
            "/models/en-ru-uk.tzf.gz"
            "/models/silero_vad.onnx.gz"
          ];
          nonConeMode = true;
          hash = "sha256-myGV60V0kUJk6wGUKv9z0/j8Q8glU6suxdzxm245OTk=";
        };

        nativeBuildInputs = [ pkgs.rustc ];

        buildPhase = ''
          rustc --edition 2024 --crate-name tinyasr --crate-type cdylib \
            --cfg 'feature="std"' --cfg 'feature="c-api"' \
            -C opt-level=3 -C codegen-units=1 -C panic=abort \
            -o libtinyasr.so src/lib.rs
        '';

        installPhase = ''
          mkdir -p $out
          cp libtinyasr.so LICENSE $out/
          for name in en-ru-uk.tzf silero_vad.onnx; do
            gzip -dc models/$name.gz > $out/$name
          done
        '';

        meta.license = pkgs.lib.licenses.gpl3Plus;
      };

    in
    {
      packages.${system} = {
        default = pkgs.rustPlatform.buildRustPackage {
          pname = "magtype";
          version = (pkgs.lib.importTOML ./Cargo.toml).package.version;
          src = pkgs.lib.fileset.toSource {
            root = ./.;
            fileset = pkgs.lib.fileset.unions [ ./Cargo.toml ./Cargo.lock ./build.rs ./src ./ui ./icons ];
          };
          cargoLock.lockFile = ./Cargo.lock;

          nativeBuildInputs = rustTools ++ [ pkgs.makeWrapper pkgs.copyDesktopItems ];
          # nixpkgs from 26.11 on makes aws-lc-sys (TLS for the model downloads) link the system library
          buildInputs = rustLibs ++ [ pkgs.aws-lc ];
          dontUseCmakeConfigure = true; # cmake is for transcribe-cpp, cargo calls it
          doCheck = false; # cargo test runs in the devShell

          MAGTYPE_TINYASR_DIR = "${tinyasr}";

          postInstall = ''
            install -Dm644 icons/magtype.svg $out/share/icons/hicolor/scalable/apps/magtype.svg
          '';

          # The window loads these at run time. In the rpath and not in LD_LIBRARY_PATH: the programs MagType starts
          # (a text editor, a file manager) must keep their own libraries.
          postFixup = ''
            patchelf --add-rpath "${pkgs.lib.makeLibraryPath windowLibs}" $out/bin/magtype
            wrapProgram $out/bin/magtype \
              --prefix PATH : "${pkgs.lib.makeBinPath (binPath ++ [ pkgs.xclip pkgs.xdotool ])}" \
              --set MAGTYPE_TINYASR_DIR "${tinyasr}"
          '';

          # The name is the window's app id: KDE finds the icon of the window by it
          desktopItems = [
            (pkgs.makeDesktopItem {
              name = "magtype";
              desktopName = "MagType";
              genericName = "Диктування";
              comment = "Голос у текст, який з’являється в активному вікні";
              exec = "magtype settings";
              icon = "magtype";
              categories = [ "Utility" "Accessibility" ];
              startupWMClass = "magtype";
            })
          ];

          meta = {
            description = "Local dictation: speak, and the text appears in the active window";
            license = pkgs.lib.licenses.gpl3Plus;
            mainProgram = "magtype";
          };
        };

        # The Python version, until the Rust one has proved itself
        python = pkgs.stdenv.mkDerivation {
          pname = "magtype-python";
          version = "1.1.0";
          src = ./.;

          nativeBuildInputs = [ pkgs.makeWrapper ];

          installPhase = ''
            mkdir -p $out/bin $out/share/magtype $out/share/icons/magtype

            # Deploy source code and assets
            cp main.py $out/share/magtype/
            cp -r core $out/share/magtype/
            if [ -d "icons" ]; then
              cp -r icons/* $out/share/icons/magtype/
            fi

            # Create a wrapper to handle environment variables and library paths
            makeWrapper ${pythonEnv}/bin/python $out/bin/magtype \
              --add-flags "$out/share/magtype/main.py" \
              --prefix LD_LIBRARY_PATH : "${pkgs.lib.makeLibraryPath runtimeLibs}:/run/opengl-driver/lib" \
              --set QT_QPA_PLATFORM "wayland;xcb" \
              --set QT_PLUGIN_PATH "${pkgs.lib.makeSearchPath pkgs.qt6.qtbase.qtPluginPrefix [ pkgs.qt6.qtbase pkgs.qt6.qtsvg ]}" \
              --set NIXOS_OZONE_WL "1" \
              --set PYTHONUNBUFFERED "1" \
              --prefix PATH : "${pkgs.lib.makeBinPath binPath}" \
              --set MAGTYPE_ICONS_PATH "$out/share/icons/magtype" \
              --set MAGTYPE_TINYASR_DIR "${tinyasr}"
          '';
        };
      };

      devShells.${system}.default = pkgs.mkShell {
        buildInputs = [
          pythonEnv
        ] ++ binPath ++ (with pkgs; [
          # The Rust version, docs/RUST_PORT.md
          cargo
          rustc
          clippy
          rustfmt
        ]) ++ rustTools ++ rustLibs;

        MAGTYPE_TINYASR_DIR = "${tinyasr}";
        LD_LIBRARY_PATH = "${pkgs.lib.makeLibraryPath runtimeLibs}:/run/opengl-driver/lib";

        shellHook = ''
          export QT_QPA_PLATFORM=wayland
          export MAGTYPE_ICONS_PATH="./icons"
          echo "🎙️ MagType dev environment loaded"
        '';
      };

      nixosModules.default = { config, lib, pkgs, ... }: {
        options.services.magtype.enable = lib.mkEnableOption "MagType AI Dictation";
        config = lib.mkIf config.services.magtype.enable {
          environment.systemPackages = [ self.packages.${pkgs.stdenv.hostPlatform.system}.default ];

          systemd.tmpfiles.rules = [
            "d /var/lib/magtype 0775 root users -"
            "d /var/lib/magtype/models 0775 root users -"
          ];
        };
      };

    };
}