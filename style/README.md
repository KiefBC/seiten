# Styling — Tailwind v4 + daisyUI v5

This project uses **Tailwind CSS v4** (CSS-first config) with **daisyUI v5**,
driven by cargo-leptos. The Tailwind binary comes from the Nix dev shell
(`tailwindcss_4`); cargo-leptos invokes it on PATH and does **not** download one.

## Files

- `input.css` — the Tailwind v4 entrypoint (`tailwind-input-file` in `Cargo.toml`).
  Uses `@import "tailwindcss"`, `@source` globs over the Rust crates, and loads
  daisyUI via `@plugin "./daisyui.mjs"` with the built-in `synthwave` theme.
- `daisyui.mjs` — **vendored, generated** self-contained daisyUI v5 plugin bundle
  (committed so the build stays Node-free). Not edited by hand.

## Regenerating `daisyui.mjs` (on a daisyUI version bump)

daisyUI v5 does not publish a single prebuilt plugin file at a stable URL
(`releases/latest/download/daisyui.mjs` 404s), so bundle it from the npm package:

```bash
TMP=$(mktemp -d)
npm install --prefix "$TMP" daisyui@5
npx -y esbuild "$TMP/node_modules/daisyui/index.js" \
  --bundle --format=esm --platform=node --outfile=style/daisyui.mjs
```

This one-time step needs npm/esbuild; the committed output is self-contained, so
`cargo leptos build` itself needs no Node/`node_modules`. Last generated from
daisyUI 5.5.23.
