#!/bin/bash
# Signs a release, which lets Stipple update itself to it. GitHub Actions runs this on the downloads
# in a folder, before it attaches everything to the release:
#
#   packaging/sign-update.sh <private key> v0.5.0 <folder>
#
# The private key is the secret STIPPLE_UPDATE_KEY of the environment "release" on GitHub, which only
# releases can use. To make a key, store it there with gh, and put its public half in update-key.pub:
#
#   packaging/sign-update.sh --new-key <file for the backup>
#
# GitHub never shows a secret again, so that file is the only copy. It doesn't belong in this repository.
#
# To replace the key, add the public half of the new one to update-key.pub as a second line and release
# that, still signed with the old key. From the release after it, sign with the new one. Take the old
# line out once hardly anyone still has a version that only knows that key.
set -euo pipefail

repository=MagicInUse/stipple
environment=release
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
    key="${2:?say where to put the backup of the private key}"
    [ ! -e "$key" ] || fail "$key exists already."
    [ ! -s "$public" ] || fail "There is a key already. Stipples that are out there only trust that one."
    # Only a release tag may use the key, not some other branch with a changed workflow.
    gh api -X PUT "repos/$repository/environments/$environment" --silent \
        -F 'deployment_branch_policy[protected_branches]=false' -F 'deployment_branch_policy[custom_branch_policies]=true'
    rules="repos/$repository/environments/$environment/deployment-branch-policies"
    if [ -z "$(gh api "$rules" -q '.branch_policies[] | select(.name == "v*" and .type == "tag") | .name')" ]; then
        gh api -X POST "$rules" --silent -f name='v*' -f type=tag
    fi
    (umask 077 && openssl genpkey -algorithm ed25519 -out "$key")
    gh secret set STIPPLE_UPDATE_KEY --env "$environment" --repo "$repository" < "$key"
    public_half "$key" > "$public"
    echo "Commit $public, and keep $key somewhere safe."
    exit
fi

key="${1:?say which private key to use}"
tag="${2:?say which release to sign, such as v0.5.0}"
folder="${3:?say where the downloads are}"
[[ "$tag" =~ ^v[0-9]+\.[0-9]+\.[0-9]+$ ]] || fail "$tag is not a version such as v0.5.0"
grep -qs "PRIVATE KEY" "$key" || fail "The private key is missing."
tr -d ' \r' < "$public" | grep -qx "$(public_half "$key")" || fail "This is not a key that Stipple checks for."
key="$(cd "$(dirname "$key")" && pwd)/$(basename "$key")"
cd "$folder"

manifest="{\"version\":\"${tag#v}\",\"files\":{"
comma=
for file in $downloads; do
    [ -s "$file" ] || fail "$file is missing."
    hash="$(sha256sum < "$file")"
    manifest+="$comma\"$file\":\"${hash%% *}\""
    comma=,
done
echo "$manifest}}" | tee update.json
openssl pkeyutl -sign -inkey "$key" -rawin -in update.json -out update.json.sig
