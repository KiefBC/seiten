FROM rust:1.99-trixie AS builder
WORKDIR /build

RUN apt-get update && apt-get install -y --no-install-recommends binaryen cmake \
    && rustup target add wasm32-unknown-unknown

# Use the same cargo-leptos release as the development shell.
RUN set -eu; \
    case "$(uname -m)" in \
        aarch64) sha=8aa36d841d69fb62fa00a3e0d8670a52dc16a9a94c2c6f96c545d889c49f18aa ;; \
        x86_64) sha=1c9cf0e1e3ffae6c8b58d29281d949dab560cea613b80d361f323f93071df7c8 ;; \
        *) exit 1 ;; \
    esac; \
    name="cargo-leptos-$(uname -m)-unknown-linux-gnu"; \
    curl -fsSL "https://github.com/leptos-rs/cargo-leptos/releases/download/v0.3.11/$name.tar.gz" -o leptos.tar.gz; \
    echo "$sha  leptos.tar.gz" | sha256sum -c -; \
    tar -xzf leptos.tar.gz --strip-components=1 -C /usr/local/bin "$name/cargo-leptos"

COPY . .
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/build/target \
    cargo leptos build --release --cargo-locked \
    && cp target/release/server /server \
    && cp -r target/site /site

FROM debian:trixie-slim
RUN --mount=type=tmpfs,target=/var/lib/apt/lists \
    apt-get update && apt-get install -y --no-install-recommends ca-certificates ffmpeg util-linux \
    && install -d -o 10001 -g 10001 /data
WORKDIR /app
COPY --from=builder /server ./server
COPY --from=builder /site ./site
ENV LEPTOS_ENV=PROD \
    LEPTOS_SITE_ADDR=0.0.0.0:3000 \
    LEPTOS_SITE_ROOT=site \
    DATABASE_URL=sqlite:///data/db.sqlite?mode=rwc
USER 10001:10001
EXPOSE 3000
CMD ["./server"]
