{
  description = "Seiten — Leptos SSR anime canon/filler manager; dev shell";

  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";
    flake-utils.url = "github:numtide/flake-utils";
  };

  outputs = { self, nixpkgs, flake-utils }:
    flake-utils.lib.eachDefaultSystem (system:
      let
        pkgs = import nixpkgs { inherit system; };
      in
      {
        devShells.default = pkgs.mkShell {
          # Tools placed on PATH inside the shell.
          packages = with pkgs; [
            # Rust toolchain (stable, from nixpkgs; wasm32-unknown-unknown
            # std is bundled — no overlay needed).
            rustc
            cargo
            rustfmt
            clippy
            rust-analyzer
            lld # wasm32 linker: nixpkgs rustc omits the bundled rust-lld,
            # so cargo-leptos's wasm build needs lld/wasm-ld on PATH.

            # Leptos / build tooling
            just
            cargo-leptos
            cargo-watch
            wasm-bindgen-cli_0_2_106 # Must match the wasm-bindgen pin in Cargo.toml.
            binaryen # wasm-opt, used by cargo-leptos release builds
            nodejs # Playwright e2e

            # Native build/runtime deps
            pkg-config
            openssl
            ffmpeg # local media metadata and synthetic test fixtures
            mediainfo # independent fixture checks
            sqlite # also provides the sqlite3 CLI for db.sqlite
          ] ++ lib.optionals stdenv.hostPlatform.isLinux [ util-linux ];

          shellHook = ''
          # Force openssl-sys to link the Nix-provided OpenSSL via pkg-config
          # instead of silently vendoring/compiling its own from source.
          export OPENSSL_NO_VENDOR=1
          echo "Seiten Environment Setup Complete"
          echo "rust: $(rustc --version)"
          '';
        };
      });
}
