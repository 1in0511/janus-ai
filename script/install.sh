#!/bin/sh
# Installs the latest release of Janus for this user, on Linux (x86-64) and macOS:
#
#   curl -fsSL https://raw.githubusercontent.com/1in0511/janus-ai/main/script/install.sh | sh
#
# Linux: the program in ~/.local/bin, its entry in the app menu. macOS: Janus.app in
# /Applications, or in ~/Applications for a user who may not write there. No root needed.
#
#   JANUS_VERSION=1.1.0   installs that version instead of the latest
#   PREFIX=/some/folder   installs there: the ~/.local of Linux, the Applications of macOS
set -eu

releases=${JANUS_RELEASES:-https://github.com/1in0511/janus-ai/releases}

say() { printf '%s\n' "$*" >&2; }
fail() {
    say "$*"
    say "All downloads: $releases"
    exit 1
}
fetch() { curl -fsSL --retry 3 -o "$2" "$1"; }

# Everything in a function, so that a download cut off half way runs nothing.
main() {
    command -v curl >/dev/null || fail "This script needs curl."
    case "$(uname -s) $(uname -m)" in
        "Linux x86_64") file=linux-x86_64.tar.gz ;;
        "Darwin arm64") file=macos-arm64.dmg ;;
        "Darwin x86_64")
            file=macos-x86_64.dmg
            # A shell running under Rosetta takes a Mac with Apple silicon for an Intel one.
            [ "$(sysctl -n hw.optional.arm64 2>/dev/null || true)" = 1 ] && file=macos-arm64.dmg
            ;;
        *) fail "There is no build of Janus for $(uname -s) on $(uname -m); it can be built from source." ;;
    esac

    version=${JANUS_VERSION:-}
    if [ -z "$version" ]; then
        # The page of the latest release is found under its tag.
        latest=$(curl -fsSLI -o /dev/null -w '%{url_effective}' "$releases/latest") ||
            fail "Could not reach $releases/latest."
        version=${latest##*/}
    fi
    version=${version#v}
    case $version in
        [0-9]*.[0-9]*) ;;
        *) fail "No release was found at $releases/latest." ;;
    esac

    work=$(mktemp -d)
    trap 'rm -rf "$work"' EXIT
    trap 'exit 130' INT TERM
    name=Janus-$version-$file
    say "Downloading $name"
    fetch "$releases/download/v$version/$name" "$work/$name" ||
        fail "Version $version has no $name."
    check

    case $file in
        *.tar.gz) install_linux ;;
        *.dmg) install_macos ;;
    esac
}

# The download is whole when it is what SHA256SUMS of the release says. Releases before
# 1.1.0 have no such file.
check() {
    fetch "$releases/download/v$version/SHA256SUMS" "$work/SHA256SUMS" 2>/dev/null || {
        # 22 is the answer that there is no such file; anything else is trouble on the way.
        [ $? = 22 ] || fail "Could not download the checksums of version $version."
        say "This release lists no checksums; the download was not checked."
        return
    }
    expected=$(awk -v name="$name" '$2 == name || $2 == "*" name { print $1 }' "$work/SHA256SUMS")
    if command -v sha256sum >/dev/null; then
        actual=$(sha256sum "$work/$name")
    else
        actual=$(shasum -a 256 "$work/$name")
    fi
    [ -n "$expected" ] && [ "$expected" = "${actual%% *}" ] ||
        fail "$name is not what the release says it should be. Nothing was installed."
}

install_linux() {
    prefix=${PREFIX:-$HOME/.local}
    tar -xzf "$work/$name" -C "$work"
    PREFIX=$prefix "$work/${name%.tar.gz}/install.sh"
    say "Janus $version is in the app menu, and here: $prefix/bin/janus"
    # The program is linked against the desktop's own libraries.
    missing=$(ldd "$prefix/bin/janus" 2>/dev/null | awk '/not found/ { print $1 }' | tr '\n' ' ')
    if [ -n "$missing" ]; then
        say "It cannot start yet, for want of: $missing"
        say "On Debian and Ubuntu, install the .deb instead; it brings them: $releases/tag/v$version"
    fi
    case ":$PATH:" in
        *":$prefix/bin:"*) ;;
        *) say "To start it as \`janus\`, add $prefix/bin to PATH." ;;
    esac
}

install_macos() {
    folder=${PREFIX:-/Applications}
    if [ -z "${PREFIX:-}" ] && [ ! -w "$folder" ]; then
        folder=$HOME/Applications
    fi
    mkdir -p "$folder" "$work/volume"
    hdiutil attach -quiet -nobrowse -readonly -mountpoint "$work/volume" "$work/$name"
    trap 'hdiutil detach -quiet "$work/volume" || true; rm -rf "$work"' EXIT
    # Copied beside the old version first: a copy that fails leaves that as it is.
    rm -rf "$folder/.Janus.new"
    cp -R "$work/volume/Janus.app" "$folder/.Janus.new"
    rm -rf "$folder/Janus.app"
    mv "$folder/.Janus.new" "$folder/Janus.app"
    say "Janus $version is in $folder."
}

main
