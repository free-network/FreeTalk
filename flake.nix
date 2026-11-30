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
      in
      {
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
          ];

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
