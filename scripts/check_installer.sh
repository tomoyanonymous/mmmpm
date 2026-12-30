#!/usr/bin/env bash
# Install mmmpm with the installer in a directory of release files, and run it.
#
# Uses the PowerShell installer on Windows and the shell installer elsewhere. The files are served
# on this computer, because the release does not exist yet, and installed into a temporary directory.
#
# Usage: scripts/check_installer.sh <directory> <expected version>
set -euo pipefail

if [ "$#" -ne 2 ]; then
  echo "usage: $0 <directory> <expected version>" >&2
  exit 2
fi

files="$(cd "$1" && pwd)"
version="$2"
port=8765
work="$(mktemp -d)"

python="$(command -v python3 || command -v python)"
"$python" -m http.server "$port" --bind 127.0.0.1 --directory "$files" 2>"$work/server.log" &
server=$!
trap 'kill "$server" 2>/dev/null || true; rm -rf "$work"' EXIT

url="http://127.0.0.1:$port"
curl -fsS --noproxy 127.0.0.1 --retry 10 --retry-connrefused --retry-delay 1 -o /dev/null "$url/"

export INSTALLER_DOWNLOAD_URL="$url" INSTALLER_NO_MODIFY_PATH=1 NO_PROXY=127.0.0.1 no_proxy=127.0.0.1
case "$(uname -s)" in
  MINGW* | MSYS*)
    windows_work="$(cygpath -w "$work")"
    export XDG_BIN_HOME="$windows_work\\bin" XDG_CONFIG_HOME="$windows_work\\config"
    # This is how users run it, except for the address.
    powershell -ExecutionPolicy Bypass -Command "irm $url/mmmpm-installer.ps1 | iex"
    ;;
  *)
    export XDG_BIN_HOME="$work/bin" XDG_CONFIG_HOME="$work/config"
    curl -fsSL "$url/mmmpm-installer.sh" | sh
    ;;
esac

actual="$("$work/bin/mmmpm" --version | tr -d '\r')"
if [ "$actual" != "mmmpm $version" ]; then
  echo "error: installed '$actual' instead of 'mmmpm $version'" >&2
  exit 1
fi

# A command that does something
mkdir "$work/song"
cd "$work/song"
export GIT_CONFIG_COUNT=2 \
  GIT_CONFIG_KEY_0=user.name GIT_CONFIG_VALUE_0=Test \
  GIT_CONFIG_KEY_1=user.email GIT_CONFIG_VALUE_1=test@example.com
"$work/bin/mmmpm" init installer-check
test -f mmmpm.toml
echo "$actual was installed and works"
