#!/bin/sh
# Uninstall Llama for Linux.
#
#   curl -fsSL https://raw.githubusercontent.com/AnuAnu22/Llama-Arch-Linux/main/uninstall.sh | sh
#
# Pass --purge to remove settings, logs, and downloaded models too. When this
# script sits next to install.sh (a clone), it reuses that copy; otherwise it
# downloads the installer and runs its --uninstall path.
set -eu

REPO="${LLAMA_APP_REPO:-AnuAnu22/Llama-Arch-Linux}"

self=$0
case "$self" in
    sh | */sh | bash | */bash | dash | */dash) self="" ;;
esac

if [ -n "$self" ] && [ -f "$self" ]; then
    dir=$(CDPATH= cd "$(dirname "$self")" && pwd)
    if [ -f "$dir/install.sh" ]; then
        exec sh "$dir/install.sh" --uninstall "$@"
    fi
fi

url="${LLAMA_APP_INSTALL_URL:-https://raw.githubusercontent.com/$REPO/main/install.sh}"
tmp=$(mktemp "${TMPDIR:-/tmp}/llama-uninstall.XXXXXX")
trap 'rm -f "$tmp"' EXIT
trap 'exit 130' INT
trap 'exit 143' TERM

if command -v curl >/dev/null 2>&1; then
    curl -fsSL "$url" -o "$tmp"
elif command -v wget >/dev/null 2>&1; then
    wget -q -O "$tmp" "$url"
else
    printf 'llama: curl or wget is required\n' >&2
    exit 1
fi

sh "$tmp" --uninstall "$@"
