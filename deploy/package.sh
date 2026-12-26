#!/bin/sh
# Build the Raspberry Pi release archive in dist/.
set -eu
cd "$(dirname "$0")/.."
VERSION=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml)
NAME=cncdrive-$VERSION-raspberrypi-arm64
# Keep the builder's home folder out of the binary.
RUSTFLAGS="--remap-path-prefix=$HOME=/build" deploy/build-pi.sh
rm -rf "dist/$NAME"
mkdir -p "dist/$NAME"
cp target/aarch64-unknown-linux-musl/release/cncdrive deploy/cncdrive.service deploy/install.sh \
    README.md LICENSE.md THIRD-PARTY.md "dist/$NAME/"
# The libraries' licences have to travel with the program.
cargo metadata --format-version 1 --filter-platform aarch64-unknown-linux-musl |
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
tar -C dist -czf "dist/$NAME.tar.gz" --owner=0 --group=0 "$NAME"
(cd dist && sha256sum "$NAME.tar.gz" > "$NAME.tar.gz.sha256")
echo "dist/$NAME.tar.gz"
