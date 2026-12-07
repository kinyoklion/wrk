{
  description = "wrk — a manager for concurrent coding-agent sessions: a TUI, and a GPUI desktop window";

  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";
    flake-utils.url = "github:numtide/flake-utils";
    rust-overlay = {
      url = "github:oxalica/rust-overlay";
      inputs.nixpkgs.follows = "nixpkgs";
    };
  };

  outputs = { self, nixpkgs, flake-utils, rust-overlay }:
    flake-utils.lib.eachDefaultSystem (system:
      let
        pkgs = import nixpkgs {
          inherit system;
          overlays = [ rust-overlay.overlays.default ];
        };
        lib = pkgs.lib;
        rustToolchain = pkgs.rust-bin.stable.latest.default.override {
          extensions = [ "rust-src" "rust-analyzer" "clippy" "rustfmt" ];
        };
        rustPlatform = pkgs.makeRustPlatform {
          cargo = rustToolchain;
          rustc = rustToolchain;
        };

        # gpui loads Vulkan, Wayland, X11 and xkbcommon at runtime, so the
        # window needs them on its library path as well as at build time.
        guiRuntimeLibs = with pkgs; [
          vulkan-loader
          wayland
          libxkbcommon
          libx11
          libxcb
          libxcursor
          libxi
          libxrandr
          fontconfig
          freetype
        ];

        version = (lib.importTOML ./Cargo.toml).package.version;
        src = lib.cleanSourceWith {
          src = ./.;
          filter = path: type:
            !(lib.hasInfix "/target" path) && !(lib.hasInfix "/.claude" path);
        };
        cargoLock = {
          lockFile = ./Cargo.lock;
          # carcimaid is a git dependency (pinned to a release tag).
          allowBuiltinFetchGit = true;
        };

        wrk = rustPlatform.buildRustPackage {
          pname = "wrk";
          inherit version src cargoLock;
          cargoBuildFlags = [ "-p" "wrk" "-p" "wrk-md" "-p" "wrk-claude-plugin" ];
          # The workspace's tests spawn PTYs and plugins; CI runs them.
          doCheck = false;
          nativeBuildInputs = [ pkgs.pkg-config ];
          meta = {
            description = "TUI manager for concurrent coding-agent sessions";
            license = lib.licenses.mit;
            mainProgram = "wrk";
          };
        };

        wrk-gui = rustPlatform.buildRustPackage {
          pname = "wrk-gui";
          inherit version src cargoLock;
          cargoBuildFlags = [ "-p" "wrk-gui" ];
          doCheck = false;
          nativeBuildInputs = with pkgs; [ pkg-config cmake clang makeWrapper ];
          buildInputs = guiRuntimeLibs;
          LIBCLANG_PATH = "${pkgs.libclang.lib}/lib";
          postInstall = ''
            wrapProgram $out/bin/wrk-gui \
              --prefix LD_LIBRARY_PATH : ${lib.makeLibraryPath guiRuntimeLibs}
            install -Dm644 packaging/wrk-gui.desktop $out/share/applications/wrk-gui.desktop
            install -Dm644 crates/gui/assets/wrk.svg $out/share/icons/hicolor/scalable/apps/wrk-gui.svg
          '';
          meta = {
            description = "Desktop window for wrk's projects, agent sessions and plugins";
            license = lib.licenses.mit;
            mainProgram = "wrk-gui";
            platforms = lib.platforms.linux;
          };
        };
      in {
        packages = {
          inherit wrk wrk-gui;
          default = wrk;
        };

        apps = {
          wrk = flake-utils.lib.mkApp { drv = wrk; };
          wrk-gui = flake-utils.lib.mkApp { drv = wrk-gui; };
          default = flake-utils.lib.mkApp { drv = wrk; };
        };

        devShells.default = pkgs.mkShell {
          packages = [
            rustToolchain
            pkgs.pkg-config
            # wrk-gui: gpui's build needs these; cargo-deb builds the .deb.
            pkgs.cmake
            pkgs.clang
            pkgs.cargo-deb
          ];
          buildInputs = guiRuntimeLibs;
          LD_LIBRARY_PATH = lib.makeLibraryPath guiRuntimeLibs;
          LIBCLANG_PATH = "${pkgs.libclang.lib}/lib";
        };
      });
}
