#!/bin/sh
# Installs Telo Studio for the current user on macOS or Linux, and opens it:
#
#   curl -fsSL https://telo.sh/studio.sh | sh
#
# It downloads this release's desktop build for this machine, holds it to checksums.txt of the same release and
# installs it: on macOS as telo-studio.app in /Applications (~/Applications when that is not writable), on Linux
# unpacked in $XDG_DATA_HOME/telo-studio (~/.local/share/telo-studio) with an entry in the applications menu. Run
# again, it downloads only a newer release, then opens Studio. It takes no arguments and never asks for root. It
# needs `sh`, `curl`, `uname`, `awk` and `sha256sum` or `shasum`.
#
# The release renders the version and the address of its files in below; a copy that still holds a placeholder is a
# template.
set -eu

VERSION='@TELO_STUDIO_VERSION@'
RELEASE_URL='@TELO_STUDIO_RELEASE_URL@'
NAME=telo-studio
SERVER='curl -fsSL https://telo.sh/studio-server.sh | sh'

fail() {
  printf 'studio.sh: %s\n' "$1" >&2
  exit 1
}

case "$VERSION$RELEASE_URL" in
  *@TELO_STUDIO_*@*) fail 'this copy is a template; run the one at https://telo.sh/studio.sh' ;;
esac
[ $# -eq 0 ] || fail "Telo Studio takes no arguments, and '$1' was given. The Studio server takes them: $SERVER -s -- $*"

os=$(uname -s | tr '[:upper:]' '[:lower:]')
case "$(uname -m)" in
  x86_64 | amd64) arch=amd64 ;;
  aarch64 | arm64) arch=arm64 ;;
  *) arch=$(uname -m | tr '[:upper:]' '[:lower:]') ;;
esac
builds='Builds exist for macOS on arm64 and amd64, Linux (glibc) on amd64 and Windows on amd64.'
instead="To use Studio in a browser instead, run the Studio server: $SERVER"
case "$os-$arch" in
  darwin-arm64) asset="${NAME}_${VERSION}_aarch64.dmg" ;;
  darwin-amd64) asset="${NAME}_${VERSION}_x64.dmg" ;;
  linux-amd64)
    if ldd --version 2>&1 | grep -qi musl; then fail "no Telo Studio for linux-amd64-musl. $builds $instead"; fi
    asset="${NAME}_${VERSION}_amd64.AppImage"
    ;;
  mingw* | msys* | cygwin*) fail 'on Windows, run this in PowerShell: irm https://telo.sh/studio.ps1 | iex' ;;
  *) fail "no Telo Studio for $os-$arch. $builds $instead" ;;
esac
if [ "$os" = linux ] && [ -z "${DISPLAY:-}${WAYLAND_DISPLAY:-}" ]; then
  fail "no graphical session is here (DISPLAY and WAYLAND_DISPLAY are not set); nothing was installed. $instead"
fi
[ -n "${HOME:-}" ] || fail 'HOME is not set; nothing was installed.'

if [ "$os" = darwin ]; then
  parent=/Applications
  [ -w "$parent" ] || parent="$HOME/Applications"
  installed="$parent/$NAME.app"
else
  case "${XDG_DATA_HOME:-}" in
    /*) parent="$XDG_DATA_HOME" ;;
    *) parent="$HOME/.local/share" ;;
  esac
  installed="$parent/$NAME"
fi

installed_version() {
  if [ "$os" = darwin ]; then
    [ ! -d "$installed" ] || defaults read "$installed/Contents/Info" CFBundleShortVersionString 2>/dev/null || true
  else
    [ ! -f "$installed/version" ] || cat "$installed/version"
  fi
}

# Whether a program of the installed Studio runs: replacing its files would break it.
is_running() {
  if [ "$os" = darwin ]; then
    ps -axo comm= | grep -qF "$installed/Contents/MacOS/"
  else
    for exe in /proc/[0-9]*/exe; do
      case "$(readlink "$exe" 2>/dev/null || true)" in "$installed"/*) return 0 ;; esac
    done
    return 1
  fi
}

# The numeric part of a version, as three numbers.
core() {
  printf '%s' "${1%%[-+]*}" | awk -F. '{ printf "%d %d %d", $1, $2, $3 }'
}

# Whether an installed version is no older than this release's.
installed_is_current() {
  [ "$1" = "$VERSION" ] && return 0
  set -- $(core "$1") $(core "$VERSION")
  [ "$1" -gt "$4" ] && return 0
  [ "$1" -eq "$4" ] && [ "$2" -gt "$5" ] && return 0
  [ "$1" -eq "$4" ] && [ "$2" -eq "$5" ] && [ "$3" -gt "$6" ] && return 0
  return 1
}

sha256_of() {
  if command -v sha256sum >/dev/null 2>&1; then
    sha256sum "$1" | awk '{ print $1 }'
  elif command -v shasum >/dev/null 2>&1; then
    shasum -a 256 "$1" | awk '{ print $1 }'
  else
    fail 'neither sha256sum nor shasum is here, so a download cannot be verified; nothing was installed.'
  fi
}

work=''
mounted=''
finish() {
  [ -z "$mounted" ] || hdiutil detach -quiet "$mounted" || true
  [ -z "$work" ] || rm -rf "$work"
}
trap finish EXIT
trap 'exit 130' INT TERM HUP

# Lays the downloaded build out as `$work/new`, in the shape it is installed in.
unpack() {
  if [ "$os" = darwin ]; then
    mkdir "$work/volume"
    hdiutil attach -quiet -nobrowse -readonly -mountpoint "$work/volume" "$work/$asset" </dev/null || return 1
    mounted="$work/volume"
    cp -R "$mounted/$NAME.app" "$work/new" || return 1
    hdiutil detach -quiet "$mounted" || return 1
    mounted=''
  else
    # Unpacked once here, so running it needs no FUSE.
    chmod 0755 "$work/$asset"
    (cd "$work" && "./$asset" --appimage-extract </dev/null >/dev/null) || return 1
    [ -x "$work/squashfs-root/AppRun" ] || return 1
    mv "$work/squashfs-root" "$work/new"
    printf '%s\n' "$VERSION" >"$work/new/version"
  fi
}

current=$(installed_version)
if [ -z "$current" ] || ! installed_is_current "$current"; then
  command -v curl >/dev/null 2>&1 || fail 'curl is not here; nothing was installed.'
  if is_running; then fail "Telo Studio $current is running; quit it and run this again to install $VERSION. Nothing was installed."; fi
  mkdir -p "$parent"
  # Beside the install, so the swap below is a rename.
  work=$(mktemp -d "$parent/.$NAME.XXXXXX")
  printf 'Downloading Telo Studio %s (%s-%s)… ' "$VERSION" "$os" "$arch"
  for file in checksums.txt "$asset"; do
    curl -fsSL "$RELEASE_URL/$file" -o "$work/$file" || { printf '\n'; fail "$RELEASE_URL/$file could not be downloaded; nothing was installed."; }
  done
  expected=$(awk -v name="$asset" '$2 == name { print $1 }' "$work/checksums.txt")
  if [ -z "$expected" ]; then
    printf '\n'
    fail "checksums.txt lists no $asset; nothing was installed."
  fi
  if [ "$(sha256_of "$work/$asset")" != "$expected" ]; then
    printf '\n'
    fail "$asset does not match checksums.txt; nothing was installed."
  fi
  printf 'verified against checksums.txt\n'
  unpack || fail "$asset could not be unpacked; nothing was installed."
  if [ -e "$installed" ]; then mv "$installed" "$work/old"; fi
  if ! mv "$work/new" "$installed"; then
    [ ! -e "$work/old" ] || mv "$work/old" "$installed"
    fail "$installed could not be written; nothing was installed."
  fi
  if [ "$os" = linux ]; then
    mkdir -p "$parent/applications"
    # Exec's quoting: a backslash before each of " ` $ \, and the string's own escaping doubles every backslash.
    quoted=$(printf '%s' "$installed/AppRun" | sed -e 's/[\\"`$]/\\&/g' -e 's/\\/\\\\/g' -e 's/%/%%/g')
    cat >"$parent/applications/$NAME.desktop" <<ENTRY
[Desktop Entry]
Type=Application
Name=Telo Studio
Comment=Author and run Telo manifests
Exec="$quoted"
Icon=$installed/$NAME.png
StartupWMClass=$NAME
Categories=Development;
Terminal=false
ENTRY
  fi
  printf 'Installed in %s\n' "$installed"
fi

finish
work=''
if [ "$os" = darwin ]; then
  open "$installed" || fail "$installed could not be opened."
else
  log="$installed/output.log"
  nohup "$installed/AppRun" </dev/null >"$log" 2>&1 &
  studio=$!
  # One that cannot start at all (a library the system lacks) ends at once.
  sleep 2
  if ! kill -0 "$studio" 2>/dev/null; then
    wait "$studio" || fail "Telo Studio did not start: $(tail -n 1 "$log"). Its output is in $log"
  fi
fi
printf 'Telo Studio is open. Next time, open it from your applications.\n'
