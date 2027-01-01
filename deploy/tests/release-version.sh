#!/usr/bin/env bash
# deploy/release-type, and deploy/release-version on a scratch repository, with
# a stand-in for `gh` that answers each commit's pull request (number, author,
# labels) from $LABELS_DIR/<commit>.

set -euo pipefail

here=$(cd "$(dirname "$0")/../.." && pwd)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

type_is() { # the type, or "error", then the author and labels
    want=$1 && shift
    got=$("$here/deploy/release-type" "$@" 2> /dev/null) || got=error
    [ "$got" = "$want" ] || { echo "expected $want, got $got: $*"; exit 1; }
}
type_is patch someone release:patch API
type_is major someone API release:major
type_is error someone
type_is error someone API
type_is error someone release:major release:patch
type_is error someone release:minor
type_is patch 'dependabot[bot]' dependencies release:patch
type_is error 'dependabot[bot]' release:major
type_is error 'dependabot[bot]' dependencies

mkdir -p "$work/repo/deploy" "$work/bin" "$work/labels"
cp "$here/deploy/release-version" "$here/deploy/release-type" "$work/repo/deploy/"
cat > "$work/bin/gh" << 'EOF'
#!/usr/bin/env bash
# gh api repos/<repo>/commits/<commit>/pulls --jq ...: the number, the author, then one label per line.
commit=$(basename "$(dirname "$2")")
cat "$LABELS_DIR/$commit" 2> /dev/null || true
EOF
chmod +x "$work/bin/gh"
export PATH="$work/bin:$PATH" LABELS_DIR="$work/labels" GITHUB_REPOSITORY=example/exchequer

cd "$work/repo"
git init -q -b main
git config user.name test && git config user.email test@example.com
merge() { # a merged pull request by $author with these labels
    git commit -q --allow-empty -m "pr"
    printf '%s\n' 1 "${author:-someone}" "$@" > "$LABELS_DIR/$(git rev-parse HEAD)"
}
expect() {
    got=$(deploy/release-version)
    [ "$got" = "$1" ] || { echo "expected $1, got $got"; exit 1; }
}

fails() {
    ! got=$(deploy/release-version 2> /dev/null) || { echo "expected an error, got $got"; exit 1; }
}

merge && git tag -a v7.0.0 -m v7.0.0
expect 7.0.0                   # already tagged: the same version again
merge release:patch
expect 7.1                     # two numbers, also after a tag with three
git tag -a v7.1 -m v7.1
expect 7.1
author='dependabot[bot]' merge release:patch dependencies
expect 7.2
merge release:major
expect 8.0                     # the largest bump since the last release
merge release:patch
expect 8.0
git tag -a v8.9 -m v8.9
merge release:patch
expect 8.10
git commit -q --allow-empty -m "no pull request"
expect 8.10
merge
fails                          # no label
git tag -a v8.10 -m v8.10
git commit -q --allow-empty -m "no pull request"
fails                          # nothing says what it is
echo "release-version: ok"
