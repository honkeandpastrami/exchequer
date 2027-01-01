#!/usr/bin/env bash
# deploy/release-version on a scratch repository, with a stand-in for `gh`
# that answers each commit's pull request author and labels from
# $LABELS_DIR/<commit>, and a pull request's own from $LABELS_DIR/<number>.

set -euo pipefail

here=$(cd "$(dirname "$0")/../.." && pwd)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

mkdir -p "$work/repo/deploy" "$work/bin" "$work/labels"
cp "$here/deploy/release-version" "$work/repo/deploy/"
cat > "$work/bin/gh" << 'EOF'
#!/usr/bin/env bash
# gh api repos/<repo>/commits/<commit>/pulls --jq ..., or repos/<repo>/pulls/<number>:
# the author, then one label per line.
case $2 in
    */commits/*) cat "$LABELS_DIR/$(basename "$(dirname "$2")")" 2> /dev/null || echo ;;
    *) cat "$LABELS_DIR/$(basename "$2")" ;;
esac
EOF
chmod +x "$work/bin/gh"
export PATH="$work/bin:$PATH" LABELS_DIR="$work/labels" GITHUB_REPOSITORY=example/exchequer

cd "$work/repo"
git init -q -b main
git config user.name test && git config user.email test@example.com
merge() { # a merged pull request by $author with these labels
    git commit -q --allow-empty -m "pr"
    printf '%s\n' "${author:-someone}" "$@" > "$LABELS_DIR/$(git rev-parse HEAD)"
}
expect() {
    got=$(deploy/release-version)
    [ "$got" = "$1" ] || { echo "expected $1, got $got"; exit 1; }
}

merge && git tag -a v7.0.0 -m v7.0.0
expect 7.0.0                   # already tagged: the same version again
merge release:patch
expect 7.1                     # two numbers, also after a tag with three
git tag -a v7.1 -m v7.1
expect 7.1
merge release:patch
expect 7.2
merge
expect 8.0                     # no label: major, the largest bump since the last release
merge release:patch
expect 8.0
git tag -a v8.0 -m v8.0
merge release:major release:patch
expect 9.0                     # release:major beats release:patch
git tag -a v9.0 -m v9.0
author='dependabot[bot]' merge release:major dependencies
expect 9.1                     # dependabot: always a patch, whatever its labels
author='dependabot[bot]' merge
expect 9.1
merge
expect 10.0                    # anyone else's pull request still counts
git tag -a v10.0 -m v10.0
for n in 1 2 3 4 5 6 7 8 9 10; do
    merge release:patch
    expect "10.$n"
    git tag -a "v10.$n" -m "v10.$n"
done
git commit -q --allow-empty -m "Bump a dependency (#206)" # linked to no pull request
printf '%s\n' 'dependabot[bot]' release:patch > "$LABELS_DIR/206"
expect 10.11                   # found by the number in its title
printf '%s\n' someone > "$LABELS_DIR/206"
expect 11.0
printf '%s\n' someone release:patch > "$LABELS_DIR/206"
expect 10.11
git commit -q --allow-empty -m "no number"
expect 11.0
echo "release-version: ok"
