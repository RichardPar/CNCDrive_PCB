#!/bin/sh
# Build a static 64-bit ARM binary (Pi Zero 2 W, 3, 4, 5).
set -eu
cd "$(dirname "$0")/.."
rustup target add aarch64-unknown-linux-musl >/dev/null
CARGO_TARGET_AARCH64_UNKNOWN_LINUX_MUSL_LINKER=rust-lld \
    cargo build --release --target aarch64-unknown-linux-musl
