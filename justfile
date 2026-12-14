_default:
    @just --list --unsorted

# Run Seiten with hot reload
dev:
    cargo leptos watch

# Build the server and browser assets
build:
    cargo leptos build

# Build optimized server and browser assets
release:
    cargo leptos build --release

# Format the Rust workspace
fmt:
    cargo fmt --all

# Check formatting without editing files
fmt-check:
    cargo fmt --all --check

# Run Clippy and treat warnings as errors
lint:
    cargo clippy --workspace --all-targets --locked -- -D warnings

# Run the Rust test suite
test:
    cargo test --workspace --locked

# Check formatting, lint, test and build both targets
check: fmt-check lint test build

# Install browser test dependencies on first use or after a lockfile change
[working-directory('end2end')]
setup:
    npm ci
    ./node_modules/.bin/playwright install chromium

# Build and run the isolated Chromium library test with mock Plex
[working-directory('end2end')]
e2e: build
    ./node_modules/.bin/tsc --noEmit
    ./node_modules/.bin/playwright test tests/library.spec.ts --project=chromium --reporter=line

# Install browser dependencies and run every check from a clean checkout
ci: setup check e2e

# Replay private benchmark inputs twice in an empty, in-memory database
benchmark-classification:
    LEPTOS_OUTPUT_NAME=seiten SEITEN_AUTO_CLASSIFY=1 cargo test --workspace --locked classification_benchmark -- --ignored --nocapture

# Compare fresh preview and an isolated v13 upgrade with promotion disabled
benchmark-preview:
    LEPTOS_OUTPUT_NAME=seiten SEITEN_AUTO_CLASSIFY=0 cargo test --workspace --locked filler::benchmark::frozen_ -- --ignored --nocapture
