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
        # Leptos 0.8.15 pins wasm-bindgen =0.2.106 (via js-sys/web-sys), but
        # nixpkgs ships wasm-bindgen-cli 0.2.121. cargo-leptos requires the CLI
        # to match the crate exactly, so build the matching 0.2.106 from crates.io.
        # MAINTENANCE: on a Leptos upgrade, check the new wasm-bindgen version in
        # Cargo.lock, bump `version` below, and re-run with both hashes set to
        # lib.fakeHash to discover the new `hash` and `cargoHash` from the build errors.
        wasmBindgenCli = pkgs.rustPlatform.buildRustPackage rec {
          pname = "wasm-bindgen-cli";
          version = "0.2.106";
          src = pkgs.fetchCrate {
            inherit pname version;
            hash = "sha256-M6WuGl7EruNopHZbqBpucu4RWz44/MSdv6f0zkYw+44=";
          };
          cargoHash = "sha256-ElDatyOwdKwHg3bNH/1pcxKI7LXkhsotlDPQjiLHBwA=";
          doCheck = false;
        };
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
            cargo-leptos
            cargo-watch
            wasmBindgenCli # generates JS<->WASM glue from the frontend .wasm;
            # pinned to 0.2.106 to match the wasm-bindgen crate (see let-binding above).
            tailwindcss_4 # v4 standalone CLI (nixpkgs `tailwindcss` is still v3);
            # cargo-leptos invokes it on PATH. Loads daisyUI via @plugin "./daisyui.mjs".
            binaryen # wasm-opt, used by cargo-leptos release builds
            nodejs # Playwright e2e

            # Native build/runtime deps
            pkg-config
            openssl
            sqlite # also provides the sqlite3 CLI for db.sqlite
          ];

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
