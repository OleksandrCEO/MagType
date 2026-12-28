{
  description = "MagType, local dictation";

  inputs = {
    nixpkgs.url = "github:nixos/nixpkgs/nixos-26.11";
  };

  outputs = { self, nixpkgs }:
    let
      system = "x86_64-linux";
      pkgs = import nixpkgs { inherit system; };

      # What MagType runs: the clipboard and the keys on Wayland and on X11, ffmpeg for `magtype transcribe`
      binPath = with pkgs; [
        wl-clipboard
        ydotool
        xclip
        xdotool
        ffmpeg
      ];

      # transcribe-cpp builds its C++ with cmake, its Vulkan backend with glslc
      rustTools = with pkgs; [ cmake shaderc pkg-config ];
      rustLibs = with pkgs; [
        spirv-headers
        vulkan-headers
        vulkan-loader
        alsa-lib # the microphone
        aws-lc # TLS for the model downloads: nixpkgs makes aws-lc-sys link the system library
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

      # The default speech engine: shared library plus the en-ru-uk model.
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

      buildEnv = {
        MAGTYPE_TINYASR_DIR = "${tinyasr}";
        # In a Nix build ggml keeps to the oldest x86-64, and without a graphics card Parakeet takes 9 times longer.
        # With these the processor has to be from 2013 (Haswell) or newer.
        TRANSCRIBE_CMAKE_ARGS = pkgs.lib.concatMapStringsSep " " (name: "-DGGML_${name}=ON") [
          "SSE42" "AVX" "AVX2" "FMA" "F16C" "BMI2"
        ];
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
          buildInputs = rustLibs;
          dontUseCmakeConfigure = true; # cmake is for transcribe-cpp, cargo calls it
          doCheck = false; # cargo test runs in the devShell

          env = buildEnv;

          postInstall = ''
            install -Dm644 icons/magtype.svg $out/share/icons/hicolor/scalable/apps/magtype.svg
          '';

          # The window loads these at run time. In the rpath and not in LD_LIBRARY_PATH: the programs MagType starts
          # (a text editor, a file manager) must keep their own libraries.
          postFixup = ''
            patchelf --add-rpath "${pkgs.lib.makeLibraryPath windowLibs}" $out/bin/magtype
            wrapProgram $out/bin/magtype \
              --prefix PATH : "${pkgs.lib.makeBinPath binPath}"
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
      };

      devShells.${system}.default = pkgs.mkShell {
        packages = (with pkgs; [ cargo rustc clippy rustfmt ]) ++ binPath ++ rustTools ++ rustLibs;

        env = buildEnv;
        LD_LIBRARY_PATH = pkgs.lib.makeLibraryPath windowLibs; # the package has them in the rpath
      };

      nixosModules.default = { config, lib, pkgs, ... }: {
        options.services.magtype.enable = lib.mkEnableOption "MagType, local dictation";
        config = lib.mkIf config.services.magtype.enable {
          environment.systemPackages = [ self.packages.${pkgs.stdenv.hostPlatform.system}.default ];

          systemd.tmpfiles.rules = [
            "d /var/lib/magtype 0755 root root -"
            # Sticky: everybody adds models, nobody replaces the files of others
            "d /var/lib/magtype/models 1775 root users -"
          ];
        };
      };

    };
}
