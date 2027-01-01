#!/bin/bash
# Signs a release that the workflow left as a draft, and publishes it.
#   tools/sign_release.sh v0.5.0             # makes, checks and uploads both files, publishes
#   DRY_RUN=1 tools/sign_release.sh v0.5.0   # leaves them in $OUT, uploads nothing
# Run it where the private key is, never on a build machine: whoever can change a release must
# not be able to sign one. It compares every file with the SHA-256 GitHub lists, writes
# SHA3-384SUMS (the version, then each file's hash), signs it, and checks the signature against
# keys/, the keys a download is checked with.
#   SIGN_KEY, SIGN_GPG   the key and the gpg to use (default: git's own settings)
#   REPO                 owner/name (default: the origin remote's)
set -euo pipefail
tag="${1:?the version tag, e.g. v0.5.0}"
[[ "$tag" =~ ^v[0-9]+\.[0-9]+\.[0-9]+$ ]] || { echo "'$tag' is no version tag" >&2; exit 2; }
here="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
key="${SIGN_KEY:-$(git -C "$here" config user.signingkey || true)}"
gpg="${SIGN_GPG:-$(git -C "$here" config gpg.program || echo gpg)}"
repo="${REPO:-$(git -C "$here" remote get-url origin | sed -E 's#^.*github\.com[:/]##; s#\.git$##')}"
[ -n "$key" ] || { echo "no signing key: set SIGN_KEY" >&2; exit 2; }
out="${OUT:-$(mktemp -d)}"; mkdir -p "$out/files"; cd "$out"

# By the list: the address by tag knows no drafts.
gh api "repos/$repo/releases?per_page=30" > releases.json
TAG="$tag" python3 -I - > wanted.txt <<'PY'
import json, os, re, sys
found = [r for r in json.load(open("releases.json")) if r["tag_name"] == os.environ["TAG"]]
if len(found) != 1:
    sys.exit(f"{len(found)} releases for {os.environ['TAG']}")
if not found[0]["draft"] and os.environ.get("DRY_RUN") != "1":
    sys.exit("the release is published already: it takes no more files")
files = [a for a in found[0]["assets"] if re.fullmatch(r"openfilter-v[0-9.]+-(linux|macos|windows)-(arm64|x64)\.zip", a["name"])]
if len(files) != 6:
    sys.exit(f"{len(files)} files instead of six packages")
for a in files:
    if not re.fullmatch(r"sha256:[0-9a-f]{64}", a.get("digest") or ""):
        sys.exit(f"{a['name']} has no SHA-256")
    print(a["digest"][7:], "", a["name"])
PY
gh release download "$tag" -R "$repo" -p 'openfilter-*.zip' -D files --clobber
(cd files && sha256sum --strict --quiet -c ../wanted.txt)
{
  echo "# release: $tag"
  while read -r _ name; do
    printf '%s  %s\n' "$(openssl dgst -sha3-384 -r "files/$name" | cut -d' ' -f1)" "$name"
  done < wanted.txt
} > SHA3-384SUMS
rm -f SHA3-384SUMS.asc
"$gpg" --armor --detach-sign --local-user "$key" --output SHA3-384SUMS.asc SHA3-384SUMS
ring="$(mktemp -d)"; trap 'rm -rf "$ring"' EXIT
gpg --homedir "$ring" --batch --quiet --import "$here"/keys/*.asc
gpg --homedir "$ring" --batch --trust-model always --verify SHA3-384SUMS.asc SHA3-384SUMS
cat SHA3-384SUMS
[ "${DRY_RUN:-}" = 1 ] && { echo "nothing uploaded; the files are in $out"; exit 0; }
gh release upload "$tag" -R "$repo" --clobber SHA3-384SUMS SHA3-384SUMS.asc
gh release edit "$tag" -R "$repo" --draft=false > /dev/null
gh api "repos/$repo/releases/tags/$tag" | python3 -I -c '
import json, sys
r = json.load(sys.stdin); names = {a["name"] for a in r["assets"]}
sys.exit(0 if not r["draft"] and {"SHA3-384SUMS", "SHA3-384SUMS.asc"} <= names else "the release is not as it should be")'
echo "$tag of $repo is signed and published"
