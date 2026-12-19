#!/bin/sh
# Install the prebuilt terminal. Keep the entry call last for piped downloads.
install_nxa() (
    set -eu
    umask 077
    case "$(uname -s)-$(uname -m)" in
        Darwin-arm64) asset=nxa-darwin-arm64.tgz ;;
        Linux-x86_64) asset=nxa-linux-x64.tgz ;;
        *) echo "nxa requires Apple Silicon macOS or x86_64 Linux." >&2; exit 1 ;;
    esac
    bin="${HOME:?HOME is required}/.local/bin"
    mkdir -p "$bin"
    tmp=$(mktemp -d "$bin/.nxa-install.XXXXXXXX")
    trap 'rm -rf "$tmp"' EXIT
    trap 'exit 1' HUP INT TERM
    repo=https://github.com/immane/nxa/releases
    url="$repo/latest/download/$asset"
    fetch() {
        curl --proto '=https' --proto-redir '=https' -sSL --connect-timeout 15 --max-time 180 "$@"
    }
    status=$(fetch -w '%{http_code}' -o "$tmp/checksum" "$url.sha256")
    case "$status" in
        200) ;;
        404)
            # GitHub excludes prereleases from latest. Accept only this repo's
            # fixed asset name under a version tag, never a URL from release notes.
            fetch -f -o "$tmp/releases" https://api.github.com/repos/immane/nxa/releases
            url=$(tr ',{' '\n' < "$tmp/releases" |
                sed -n "s|^[[:space:]]*\"browser_download_url\": *\"\\($repo/download/v[0-9A-Za-z.-]*/${asset%.tgz}[.]tgz\\)\".*|\\1|p" |
                head -n 1)
            [ -n "$url" ] || { echo "No nxa terminal package published yet." >&2; exit 1; }
            fetch -f -o "$tmp/checksum" "$url.sha256"
            ;;
        *) echo "Cannot download nxa checksum (HTTP $status)." >&2; exit 1 ;;
    esac
    echo "Downloading $url"
    fetch -f -o "$tmp/$asset" "$url"
    if command -v sha256sum >/dev/null; then
        digest=$(sha256sum "$tmp/$asset")
    else
        digest=$(shasum -a 256 "$tmp/$asset")
    fi
    [ "$(cat "$tmp/checksum")" = "${digest%% *}  $asset" ] || {
        echo "nxa checksum verification failed." >&2; exit 1
    }
    tar -xzf "$tmp/$asset" -C "$tmp" nxa nxa-config-multicall
    if [ -L "$bin/.nxa-managed" ] || [ -d "$bin/.nxa-managed" ]; then
        echo "Invalid nxa installation marker." >&2; exit 1
    fi
    for file in nxa nxa-config-multicall; do
        dest="$bin/$file"
        if [ -L "$dest" ] || { [ -e "$dest" ] && { [ ! -f "$dest" ] || [ ! -f "$bin/.nxa-managed" ]; }; }; then
            echo "Existing installation at $dest; move it first." >&2; exit 1
        fi
        chmod 755 "$tmp/$file"
    done
    "$tmp/nxa" --version
    touch "$tmp/.nxa-managed"
    mv -f "$tmp/.nxa-managed" "$bin/"
    mv -f "$tmp/nxa-config-multicall" "$bin/"
    mv -f "$tmp/nxa" "$bin/"
    if [ "$(command -v nxa || :)" = "$bin/nxa" ]; then
        echo 'Ready! Run nxa in your project.'
    else
        echo 'Run now: "$HOME/.local/bin/nxa"'
        echo 'Add to your shell profile: export PATH="$HOME/.local/bin:$PATH"'
    fi
)
install_nxa
