#!/bin/sh
# Builds the release archive that install.sh downloads.
#
# Produces, under target/package/:
#   llama-app-$ARCH.tar.gz          (stable asset name used by "latest")
#   llama-app-$ARCH.tar.gz.sha256
#
# The archive layout is:
#   llama-app/llama-app   the GTK4 binary (installed as `llama-app`)
#   llama-app/llama.png   256x256 launcher icon
#   llama-app/LICENSE
#   llama-app/VERSION
#
# Usage:
#   scripts/package-linux.sh
#   SKIP_BUILD=1 scripts/package-linux.sh   # reuse target/release/llama-shell
set -eu
cd "$(dirname "$0")/.."

VERSION="${VERSION:-$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -n 1)}"
[ -n "$VERSION" ] || {
    echo "package: could not read the workspace version from Cargo.toml" >&2
    exit 1
}

case "$(uname -m)" in
    x86_64 | amd64) ARCH=x86_64 ;;
    aarch64 | arm64) ARCH=aarch64 ;;
    *)
        echo "package: unsupported architecture: $(uname -m)" >&2
        exit 1
        ;;
esac

if [ "${SKIP_BUILD:-0}" != 1 ]; then
    cargo build --release -p llama-shell
fi
[ -x target/release/llama-shell ] || {
    echo "package: target/release/llama-shell is missing (run without SKIP_BUILD)" >&2
    exit 1
}

STAGE=target/package/llama-app
OUT=target/package/llama-app-$ARCH.tar.gz
rm -rf "$STAGE" "$OUT" "$OUT.sha256"
mkdir -p "$STAGE"

install -m 755 target/release/llama-shell "$STAGE/llama-app"
# Release builds keep symbols by default; the installer never debugs them.
strip --strip-unneeded "$STAGE/llama-app" 2>/dev/null || true
install -m 644 crates/shell/assets/app-icon.png "$STAGE/llama.png"
install -m 644 LICENSE "$STAGE/LICENSE"
printf '%s\n' "$VERSION" >"$STAGE/VERSION"

# GNU tar is the default on Arch and GitHub's Arch container.
tar --owner=0 --group=0 -C target/package -czf "$OUT" llama-app 2>/dev/null ||
    tar -C target/package -czf "$OUT" llama-app
(
    cd target/package
    sha256sum "llama-app-$ARCH.tar.gz" >"llama-app-$ARCH.tar.gz.sha256"
)

printf 'Built %s\n' "$OUT"
printf 'Built %s\n' "$OUT.sha256"
ls -lh "$OUT"
