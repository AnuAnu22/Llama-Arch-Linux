#!/bin/sh
# Llama for Linux — installer and uninstaller.
#
# Install (Arch Linux, per-user, no sudo):
#   curl -fsSL https://raw.githubusercontent.com/AnuAnu22/Llama-Arch-Linux/main/install.sh | sh
#
# Uninstall:
#   curl -fsSL https://raw.githubusercontent.com/AnuAnu22/Llama-Arch-Linux/main/install.sh | sh -s -- --uninstall
#
# Options:
#   --uninstall          Remove the app, launcher entry, and icon
#   --purge              Also remove settings, logs, and downloaded models
#   --prefix DIR         Install under DIR (default: $HOME/.local)
#   --help               Show this help
#
# Environment:
#   LLAMA_APP_REPO       GitHub repo (default: AnuAnu22/Llama-Arch-Linux)
#   LLAMA_APP_VERSION    Release tag to install (default: latest)
#   LLAMA_APP_BASE_URL   Override the artifact directory (mirrors/testing)
#   LLAMA_APP_SKIP_CHECKSUM=1  Skip sha256 verification
set -eu

REPO="${LLAMA_APP_REPO:-AnuAnu22/Llama-Arch-Linux}"
VERSION="${LLAMA_APP_VERSION:-latest}"
PREFIX="${HOME}/.local"
ACTION=install
PURGE=0

usage() {
    cat <<'EOF'
Llama for Linux — installer and uninstaller

Usage:
  install.sh                     Install the latest release for this user
  install.sh --uninstall         Remove the app (keeps settings and models)
  install.sh --uninstall --purge Remove the app and all of its data
  install.sh --prefix DIR        Install under DIR (default: ~/.local)

The app is installed as:
  DIR/bin/llama-app              launcher on PATH
  DIR/lib/llama-app/             binary and license
  $XDG_DATA_HOME/applications/   launcher entry
  $XDG_DATA_HOME/icons/          launcher icon

Uninstalling keeps settings, logs, and models unless --purge is given.
The llama.cpp runtime installed by llama.app (if any) is left untouched.

Environment:
  LLAMA_APP_REPO       GitHub repo (default: AnuAnu22/Llama-Arch-Linux)
  LLAMA_APP_VERSION    Release tag to install (default: latest)
  LLAMA_APP_BASE_URL   Override the artifact directory (mirrors/testing)
  LLAMA_APP_SKIP_CHECKSUM=1  Skip sha256 verification
EOF
}

die() {
    printf 'llama: %s\n' "$*" >&2
    exit 1
}

while [ "$#" -gt 0 ]; do
    case "$1" in
        --uninstall | --remove)
            ACTION=uninstall
            ;;
        --purge)
            ACTION=uninstall
            PURGE=1
            ;;
        --prefix)
            [ "$#" -ge 2 ] || die "--prefix needs a directory"
            PREFIX=$2
            shift
            ;;
        --prefix=*)
            PREFIX=${1#*=}
            ;;
        --help | -h)
            usage
            exit 0
            ;;
        *)
            die "unknown option: $1 (try --help)"
            ;;
    esac
    shift
done

[ -n "$PREFIX" ] || die "the install prefix is empty"
PREFIX=${PREFIX%/}
BINDIR=$PREFIX/bin
LIBDIR=$PREFIX/lib/llama-app

XDG_DATA_HOME=${XDG_DATA_HOME:-$HOME/.local/share}
XDG_CONFIG_HOME=${XDG_CONFIG_HOME:-$HOME/.config}
XDG_STATE_HOME=${XDG_STATE_HOME:-$HOME/.local/state}
XDG_CACHE_HOME=${XDG_CACHE_HOME:-$HOME/.cache}

DESKTOP_ENTRY=$XDG_DATA_HOME/applications/org.ggml.llama.linux.desktop
DESKTOP_ICON=$XDG_DATA_HOME/icons/hicolor/256x256/apps/llama.png
AUTOSTART_ENTRY=$XDG_CONFIG_HOME/autostart/org.ggml.llama.linux.desktop

uninstall() {
    # Stop a running instance. Both names cover releases before the binary was
    # installed as `llama-app`.
    pkill -x llama-app 2>/dev/null || true
    pkill -x llama-shell 2>/dev/null || true

    # Let the binary remove its own launcher entry while it still exists, then
    # remove the known paths too (covers an already-missing or older binary).
    if [ -x "$LIBDIR/llama-app" ]; then
        "$LIBDIR/llama-app" --remove-integration >/dev/null 2>&1 || true
    fi
    rm -f "$BINDIR/llama-app" "$DESKTOP_ENTRY" "$DESKTOP_ICON" "$AUTOSTART_ENTRY"
    # Clean up entries written by older builds into the app data directory
    # instead of the XDG-scanned one.
    rm -f "$XDG_DATA_HOME/llama/applications/org.ggml.llama.linux.desktop"
    rm -f "$XDG_DATA_HOME/llama/icons/hicolor/256x256/apps/llama.png"
    rm -rf "$LIBDIR"

    if command -v update-desktop-database >/dev/null 2>&1; then
        update-desktop-database "$XDG_DATA_HOME/applications" >/dev/null 2>&1 || true
    fi

    if [ "$PURGE" -eq 1 ]; then
        rm -rf "$XDG_CONFIG_HOME/llama" "$XDG_STATE_HOME/llama" "$XDG_CACHE_HOME/llama"
        printf 'Removed Llama settings, logs, and downloaded models.\n'
    else
        printf 'Kept your settings, logs, and models (use --purge to remove them).\n'
    fi
    printf 'Llama has been uninstalled.\n'
}

check_runtime() {
    missing=""
    if command -v ldconfig >/dev/null 2>&1; then
        ldconfig -p 2>/dev/null | grep -q 'libgtk-4\.so\.1' || missing="$missing gtk4"
        ldconfig -p 2>/dev/null | grep -q 'libwebkitgtk-6\.0\.so' || missing="$missing webkitgtk-6.0"
    fi
    if [ -n "$missing" ]; then
        cat >&2 <<EOF
llama: missing runtime libraries:$missing

Install them first (Arch Linux):
  sudo pacman -S --needed gtk4 webkitgtk-6.0

For the pinned tray flyout (optional):
  sudo pacman -S --needed gtk4-layer-shell

On other distributions, install the GTK4 and WebKitGTK 6.0 runtime packages.
EOF
        exit 1
    fi
}

fetch() { # URL DESTINATION
    if command -v curl >/dev/null 2>&1; then
        curl -fL --retry 3 --connect-timeout 15 -o "$2" "$1"
    elif command -v wget >/dev/null 2>&1; then
        wget -q -O "$2" "$1"
    else
        die "curl or wget is required to download the release"
    fi
}

if [ "$ACTION" = uninstall ]; then
    uninstall
    exit 0
fi

check_runtime

case "$(uname -m)" in
    x86_64 | amd64) ARCH=x86_64 ;;
    aarch64 | arm64) ARCH=aarch64 ;;
    *) die "unsupported architecture: $(uname -m)" ;;
esac

if [ -n "${LLAMA_APP_BASE_URL:-}" ]; then
    URL="${LLAMA_APP_BASE_URL%/}/llama-app-$ARCH.tar.gz"
elif [ "$VERSION" = latest ]; then
    URL="https://github.com/$REPO/releases/latest/download/llama-app-$ARCH.tar.gz"
else
    URL="https://github.com/$REPO/releases/download/v${VERSION#v}/llama-app-$ARCH.tar.gz"
fi

tmp=$(mktemp -d "${TMPDIR:-/tmp}/llama-install.XXXXXX")
trap 'rm -rf "$tmp"' EXIT
trap 'exit 130' INT
trap 'exit 143' TERM

printf 'Downloading %s\n' "$URL"
fetch "$URL" "$tmp/llama-app.tar.gz" || die "could not download $URL"

if [ "${LLAMA_APP_SKIP_CHECKSUM:-0}" != 1 ]; then
    if fetch "$URL.sha256" "$tmp/llama-app.sha256" 2>/dev/null; then
        expected=$(awk '{print $1}' "$tmp/llama-app.sha256")
        actual=$(sha256sum "$tmp/llama-app.tar.gz" | awk '{print $1}')
        [ -n "$expected" ] && [ "$expected" = "$actual" ] ||
            die "checksum verification failed"
    else
        die "no checksum published for this release (set LLAMA_APP_SKIP_CHECKSUM=1 to bypass)"
    fi
fi

mkdir -p "$tmp/extract"
tar -xzf "$tmp/llama-app.tar.gz" -C "$tmp/extract"
SRC=$tmp/extract/llama-app
[ -x "$SRC/llama-app" ] || die "the archive does not contain llama-app/llama-app"

install -d "$BINDIR" "$LIBDIR"
install -m 755 "$SRC/llama-app" "$LIBDIR/llama-app"
if [ -f "$SRC/llama.png" ]; then
    install -m 644 "$SRC/llama.png" "$LIBDIR/llama.png"
fi
if [ -f "$SRC/LICENSE" ]; then
    install -m 644 "$SRC/LICENSE" "$LIBDIR/LICENSE"
fi
if [ -f "$SRC/VERSION" ]; then
    install -m 644 "$SRC/VERSION" "$LIBDIR/VERSION"
fi
ln -sfn "$LIBDIR/llama-app" "$BINDIR/llama-app"

if ! installed_version=$("$LIBDIR/llama-app" --version 2>&1); then
    rm -rf "$LIBDIR" "$BINDIR/llama-app"
    printf 'llama: the installed binary could not run:\n%s\n' "$installed_version" >&2
    printf 'Install the runtime packages listed above and try again.\n' >&2
    exit 1
fi

if "$LIBDIR/llama-app" --integrate >/dev/null 2>&1; then
    :
else
    printf 'warning: could not install the launcher entry; run `%s --integrate` manually.\n' \
        "$LIBDIR/llama-app" >&2
fi

printf '\n%s installed.\n\n' "$installed_version"
printf '  Launch from a terminal:  llama-app\n'
printf '  Or open "Llama" from your application launcher.\n'

case ":$PATH:" in
    *":$BINDIR:"*) ;;
    *)
        printf '\n  %s is not on PATH. Add this to your shell profile:\n' "$BINDIR"
        printf '    export PATH="%s:$PATH"\n' "$BINDIR"
        ;;
esac

printf '\nUninstall:\n  curl -fsSL https://raw.githubusercontent.com/%s/main/install.sh | sh -s -- --uninstall' "$REPO"
if [ "$PREFIX" != "$HOME/.local" ]; then
    printf ' --prefix "%s"' "$PREFIX"
fi
printf '\n'
