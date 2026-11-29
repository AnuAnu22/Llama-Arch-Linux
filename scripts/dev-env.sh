#!/usr/bin/env bash
# Development environment for the Llama Linux port.
#
# The supported setup is the Arch package `webkitgtk-6.0` installed system-wide.
# If you are compiling against a user-local extraction instead (useful on a
# machine without root), point LLAMA_WEBKIT6_PREFIX at the extraction root:
#
#   export LLAMA_WEBKIT6_PREFIX="$HOME/.local/opt/webkitgtk-6.0"
#   source scripts/dev-env.sh
#
# A user-local extraction can compile and link, but WebKitGTK hardcodes its
# helper-process directory under /usr/lib/webkitgtk-6.0, so running the GUI
# still requires the system package.

if [ -n "${LLAMA_WEBKIT6_PREFIX:-}" ]; then
    export PKG_CONFIG_PATH="${LLAMA_WEBKIT6_PREFIX}/usr/lib/pkgconfig${PKG_CONFIG_PATH:+:${PKG_CONFIG_PATH}}"
    export LD_LIBRARY_PATH="${LLAMA_WEBKIT6_PREFIX}/usr/lib${LD_LIBRARY_PATH:+:${LD_LIBRARY_PATH}}"
fi
