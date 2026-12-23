#!/bin/bash
# Lets Stipple update itself to a release. Run it once GitHub Actions has attached the downloads,
# and before marking the release as the latest one:
#
#   packaging/sign-update.sh <private key> v0.5.0
#   gh release edit v0.5.0 --latest
#
# It needs gh and openssl, which Git Bash on Windows has or can use.
#
# The private key never belongs in this repository or on GitHub. To make one, and put its public
# half in packaging/update-key.pub:
#
#   packaging/sign-update.sh --new-key <private key>
#
# With a folder as third argument it signs the downloads in there and publishes nothing.
set -euo pipefail

repository=MagicInUse/stipple
downloads="Stipple-windows.zip Stipple-linux-x86_64.tar.gz"
public="$(cd "$(dirname "$0")" && pwd)/update-key.pub"

fail() {
    echo "$1" >&2
    exit 1
}

public_half() {
    openssl pkey -in "$1" -pubout -outform DER | tail -c 32 | od -An -v -tx1 | tr -d ' \r\n'
}

if [ "${1:-}" = "--new-key" ]; then
    key="${2:?say where to put the private key}"
    [ ! -e "$key" ] || fail "$key exists already. A new key can't update the Stipples that are out there."
    (umask 077 && openssl genpkey -algorithm ed25519 -out "$key")
    public_half "$key" > "$public"
    echo "Keep a copy of $key somewhere safe: without it, nobody's Stipple can update itself any more."
    exit
fi

key="${1:?say which private key to use}"
tag="${2:?say which release to sign, such as v0.5.0}"
[[ "$tag" =~ ^v[0-9]+\.[0-9]+\.[0-9]+$ ]] || fail "$tag is not a version such as v0.5.0"
[ "$(public_half "$key")" = "$(tr -d ' \r\n' < "$public")" ] || fail "This is not the key that Stipple checks for."

key="$(cd "$(dirname "$key")" && pwd)/$(basename "$key")"
if [ $# -ge 3 ]; then
    cd "$3"
else
    folder="$(mktemp -d)"
    trap 'rm -rf "$folder"' EXIT
    cd "$folder"
    # A signature says that the files are fine, so make sure that Actions made them.
    gh api "repos/$repository/releases/tags/$tag" -q '.assets[] | "\(.name) \(.uploader.login)"' | tr -d '\r' > uploaders
    for file in $downloads; do
        grep -qxF "$file github-actions[bot]" uploaders || fail "$file is missing, or wasn't attached by GitHub Actions."
        gh release download "$tag" --repo "$repository" --pattern "$file" --pattern "$file.sha256"
        sha256sum -c "$file.sha256"
    done
fi

{
    printf '{"version":"%s","files":{' "${tag#v}"
    comma=
    for file in $downloads; do
        printf '%s"%s":"%s"' "$comma" "$file" "$(sha256sum < "$file" | cut -c 1-64)"
        comma=,
    done
    printf '}}\n'
} > update.json
openssl pkeyutl -sign -inkey "$key" -rawin -in update.json -out update.json.sig
cat update.json

if [ $# -lt 3 ]; then
    gh release upload "$tag" update.json update.json.sig --repo "$repository"
    echo "Signed. Now make it the latest: gh release edit $tag --latest --repo $repository"
fi
