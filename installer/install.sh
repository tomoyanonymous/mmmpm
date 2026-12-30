#!/bin/sh
# Installs mmmpm and mimium on Linux and macOS:
#
#   curl -LsSf https://github.com/tomoyanonymous/mmmpm/releases/latest/download/install.sh | sh
#
# mmmpm-installer.sh, which this runs, documents further options. Everything is inside of a
# function, so that an incomplete download does nothing.
set -eu

main() {
    base="${MMMPM_INSTALLER_URL:-https://github.com/tomoyanonymous/mmmpm/releases/latest/download}"
    script="$(mktemp)"
    trap 'rm -f "$script"' EXIT
    curl -LsSf "$base/mmmpm-installer.sh" -o "$script"
    sh "$script"

    # The same order as in mmmpm-installer.sh
    bin="${XDG_BIN_HOME:-$HOME/.local/bin}"
    bin="${MMMPM_INSTALL_DIR:-${CARGO_DIST_FORCE_INSTALL_DIR:-${MMMPM_UNMANAGED_INSTALL:-$bin}}}"
    mmmpm="$bin/mmmpm"
    if ! "$mmmpm" mimium install; then
        echo "mmmpm is installed, but mimium is not. To try again, run: $mmmpm mimium install" >&2
        exit 1
    fi
}

main
