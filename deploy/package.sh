#!/bin/sh
# Build a release archive in dist/.
#   deploy/package.sh            64-bit ARM Linux (Raspberry Pi and other boards)
#   deploy/package.sh x86_64     64-bit Linux PC
#   deploy/package.sh windows    64-bit Windows (needs mingw-w64 and zip)
set -eu
cd "$(dirname "$0")/.."
LINKER=rust-lld
case ${1:-arm64} in
    arm64) TARGET=aarch64-unknown-linux-musl; SUFFIX=linux-arm64 ;;
    x86_64) TARGET=x86_64-unknown-linux-musl; SUFFIX=linux-x86_64 ;;
    windows) TARGET=x86_64-pc-windows-gnu; SUFFIX=windows-x86_64; LINKER=x86_64-w64-mingw32-gcc ;;
    *) echo "usage: $0 [arm64|x86_64|windows]" >&2; exit 1 ;;
esac
VERSION=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml)
NAME=cncdrive-$VERSION-$SUFFIX
# A static binary; keep the builder's home folder out of it.
rustup target add "$TARGET" >/dev/null 2>&1
env "CARGO_TARGET_$(echo "$TARGET" | tr 'a-z-' 'A-Z_')_LINKER=$LINKER" \
    RUSTFLAGS="--remap-path-prefix=$HOME=/build" \
    cargo build --release --target "$TARGET"
rm -rf "dist/$NAME"
mkdir -p "dist/$NAME"
cp README.md LICENSE.md THIRD-PARTY.md docs/manual.pdf "dist/$NAME/"
if [ "$SUFFIX" = windows-x86_64 ]; then
    cp "target/$TARGET/release/cncdrive.exe" "dist/$NAME/"
else
    cp "target/$TARGET/release/cncdrive" deploy/cncdrive.service deploy/install.sh "dist/$NAME/"
fi
# The libraries' licences have to travel with the program.
cargo metadata --format-version 1 --filter-platform "$TARGET" |
    python3 -c '
import json, pathlib, shutil, sys
meta, out = json.load(sys.stdin), pathlib.Path(sys.argv[1])
used = {n["id"] for n in meta["resolve"]["nodes"]}
for p in meta["packages"]:
    if p["id"] not in used or p["name"] == "cncdrive":
        continue
    found = [f for f in pathlib.Path(p["manifest_path"]).parent.iterdir()
             if f.is_file() and f.name.upper().startswith(("LICENSE", "LICENCE", "COPYING", "COPYRIGHT", "NOTICE", "UNLICENSE"))]
    if not found:
        print("no licence file:", p["name"], p["version"], p["license"], file=sys.stderr)
        continue
    folder = out / (p["name"] + "-" + p["version"])
    folder.mkdir(parents=True)
    for f in found:
        shutil.copy(f, folder / f.name)
' "dist/$NAME/licences"
# Texts for libraries that are published without their licence file.
cp -r deploy/licences/. "dist/$NAME/licences/"
if [ "$SUFFIX" = windows-x86_64 ]; then
    # The C runtime is linked into the program, so its notices travel too.
    mkdir -p "dist/$NAME/licences/mingw-w64"
    cp /usr/share/doc/mingw-w64-common/copyright "dist/$NAME/licences/mingw-w64/"
    ARCHIVE=$NAME.zip
    rm -f "dist/$ARCHIVE"
    (cd dist && zip -qr "$ARCHIVE" "$NAME")
else
    ARCHIVE=$NAME.tar.gz
    tar -C dist -czf "dist/$ARCHIVE" --owner=0 --group=0 "$NAME"
fi
(cd dist && sha256sum "$ARCHIVE" > "$ARCHIVE.sha256")
echo "dist/$ARCHIVE"
