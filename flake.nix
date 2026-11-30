{
  description = "FreeTalk - a forum for Freenet - development environment";

  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";
    rust-overlay = {
      url = "github:oxalica/rust-overlay";
      inputs.nixpkgs.follows = "nixpkgs";
    };
    flake-utils.url = "github:numtide/flake-utils";
    freenet-shared = {
      url = "github:free-network/freenet-shared";
      inputs.nixpkgs.follows = "nixpkgs";
    };
  };

  outputs = { self, nixpkgs, rust-overlay, flake-utils, freenet-shared, ... }:
    flake-utils.lib.eachDefaultSystem (system:
      let
        overlays = [ (import rust-overlay) ];
        pkgs = import nixpkgs {
          inherit system overlays;
        };
        freenet-shared-pkg = freenet-shared.packages.${system}.default;

        rustToolchain = pkgs.rust-bin.stable.latest.default.override {
          extensions = [ "rust-src" "rust-analyzer" "clippy" "rustfmt" ];
          targets = [ "wasm32-unknown-unknown" ];
        };

        # The native desktop app (apps/, its own Cargo workspace). Rune's winit and
        # wgpu link libxkbcommon and dlopen the rest at run time (wayland, X11,
        # Vulkan/EGL, fontconfig), so these go on LD_LIBRARY_PATH as well as in the
        # build inputs. GPU drivers come from NixOS's /run/opengl-driver.
        desktopLibs = with pkgs; [
          libxkbcommon
          wayland
          vulkan-loader
          libGL
          fontconfig
          libx11
          libxcursor
          libxi
          libxrandr
          libxcb
        ];
        desktopLibPath = pkgs.lib.makeLibraryPath desktopLibs;

        # apps/ needs files outside it (common/ by path, the root Cargo.toml that
        # common/ inherits from, the logo and the committed delegate WASM), so the
        # source is the repo minus build outputs.
        desktopSrc = pkgs.lib.cleanSourceWith {
          src = ./.;
          filter = path: type:
            let rel = pkgs.lib.removePrefix (toString ./. + "/") (toString path);
            in !(pkgs.lib.hasPrefix "target" rel
              || pkgs.lib.hasPrefix "apps/target" rel
              || pkgs.lib.hasInfix "node_modules" rel);
        };

        desktop = (pkgs.makeRustPlatform {
          cargo = rustToolchain;
          rustc = rustToolchain;
        }).buildRustPackage {
          pname = "river-desktop";
          version = (builtins.fromTOML (builtins.readFile ./apps/Cargo.toml)).workspace.package.version;
          src = desktopSrc;
          cargoRoot = "apps";
          buildAndTestSubdir = "apps";
          cargoLock = {
            lockFile = ./apps/Cargo.lock;
            # Every git crate comes from one pinned Rune rev; fetch it with
            # builtins.fetchGit instead of keeping a hash per crate.
            allowBuiltinFetchGit = true;
          };
          cargoBuildFlags = [ "-p" "river-desktop" ];
          # Rune's crates include files from sibling crates of its repository
          # (rune-text: `../../../rune/assets/Inter-*.ttf`), but the vendor dir
          # names each crate `<name>-<version>`. Recreate the repo's directory
          # names beside them, without a Cargo.toml so cargo does not treat them
          # as packages.
          preBuild = ''
            vendor="$NIX_BUILD_TOP/cargo-vendor-dir"
            for crate in "$vendor"/*-0.0.1; do
              short="$vendor/$(basename "$crate" -0.0.1)"
              [ -e "$short" ] && continue
              mkdir "$short"
              for f in "$crate"/*; do
                [ "$(basename "$f")" = Cargo.toml ] || ln -s "$f" "$short/"
              done
            done
          '';
          # The tests render scenes and need a GPU or lavapipe; run them in the dev shell.
          doCheck = false;
          nativeBuildInputs = [ pkgs.pkg-config pkgs.makeWrapper ];
          buildInputs = desktopLibs;
          postFixup = ''
            wrapProgram $out/bin/river --prefix LD_LIBRARY_PATH : ${desktopLibPath}
          '';
          meta.mainProgram = "river";
        };
      in
      {
        packages.desktop = desktop;

        devShells.default = pkgs.mkShell {
          buildInputs = with pkgs; [
            # Rust toolchain
            rustToolchain
            cargo-watch
            cargo-edit
            cargo-make

            # Dioxus CLI: keep in step with `dioxus` in Cargo.lock
            dioxus-cli

            # Build dependencies
            pkg-config
            openssl
            nodejs

            # For WASM. dx refuses to build unless wasm-bindgen-cli matches the
            # `wasm-bindgen` version in Cargo.lock exactly; bump both together.
            wasm-pack
            wasm-bindgen-cli_0_2_130
            binaryen # wasm-opt

            # System jemalloc (for tikv-jemalloc-sys)
            jemalloc

            # Development tools
            just
            bacon

            # Freenet shared tools (deploy-tool)
            freenet-shared-pkg
          ] ++ desktopLibs;

          # apps/ (desktop app): the linker needs libxkbcommon, and the GUI dlopens
          # wayland, X11, Vulkan and fontconfig when run with `cargo run`.
          LIBRARY_PATH = desktopLibPath;
          LD_LIBRARY_PATH = desktopLibPath;

          RUST_SRC_PATH = "${rustToolchain}/lib/rustlib/src/rust/library";

          # Use system jemalloc instead of building from source
          JEMALLOC_OVERRIDE = "${pkgs.jemalloc}/lib/libjemalloc.so";

          shellHook = ''
            echo "FreeTalk environment"
            echo "  cargo make test     - run contract/common/delegate tests"
            echo "  cd ui && npm ci && npm run build:css  - once, before dx serve (builds ui/assets/styles.css)"
            echo "  dx serve            - start UI dev server (from ui/)"
            echo "Rust: $(rustc --version) | $(dx --version) | wasm-bindgen $(wasm-bindgen --version)"
          '';
        };
      }
    );
}
