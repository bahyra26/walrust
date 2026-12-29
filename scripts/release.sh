#!/usr/bin/env bash
# Prepares a release of one target: the version, its changelog, a commit and the tag
# v{major}.{minor}.{patch}-{platform}_{arch}.{build}. Nothing is pushed unless PUSH names a
# remote. The tag is our own identifier, not SemVer: the version in Cargo.toml stays plain.
#
#   scripts/release.sh linux_amd64            another build of this version
#   scripts/release.sh linux_amd64 patch      1.2.3 -> 1.2.4 (or minor, major)
#   PUSH=cakadi190 scripts/release.sh windows_amd64 minor
#
# Only targets that are built are accepted. windows_amd64 brings windows_386 along: one
# installer and one release hold both.
set -euo pipefail
cd "$(dirname "$0")/.."

die() {
    echo "release: $*" >&2
    exit 1
}

target=${1:-}
bump=${2:-none}
[[ $target == linux_amd64 || $target == windows_amd64 ]] || die "say linux_amd64 or windows_amd64"
[[ $bump == none || $bump == patch || $bump == minor || $bump == major ]] ||
    die "the version grows by patch, minor or major"
[[ -z $(git status --porcelain) ]] || die "commit or put away your changes first"
branch=$(git symbolic-ref --short HEAD) || die "no branch is checked out"

version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -n1)
[[ $version =~ ^([0-9]+)\.([0-9]+)\.([0-9]+)$ ]] || die "Cargo.toml says '$version'"
major=${BASH_REMATCH[1]} minor=${BASH_REMATCH[2]} patch=${BASH_REMATCH[3]}
case $bump in
major) version=$((major + 1)).0.0 ;;
minor) version=$major.$((minor + 1)).0 ;;
patch) version=$major.$minor.$((patch + 1)) ;;
esac

# Tags that only the remote has count too.
if [[ -n ${PUSH:-} ]]; then
    git fetch --quiet --tags "$PUSH"
fi

if [[ $bump != none ]]; then
    last=$(git describe --tags --abbrev=0 --match 'v*' 2>/dev/null || true)
    notes=$(git log --no-merges --format='- %s' "${last:+$last..}HEAD" | tr -d '<>')
    [[ -n $notes ]] || die "nothing is new since $last"
    sed -i "0,/^version = \".*\"/s//version = \"$version\"/" Cargo.toml
    cargo update --workspace --offline --quiet
    # Newest first. Reword it before pushing, if the commit subjects do not tell it well.
    if ! grep -q "^## ${version//./\\.} " assets/changelog.md; then
        old=$(cat assets/changelog.md)
        printf '## %s %s\n\n%s\n\n%s\n' "$version" "$(date +%F)" "$notes" "$old" >assets/changelog.md
    fi
    git commit --quiet -m "Walrust $version" Cargo.toml Cargo.lock assets/changelog.md
fi

highest=$(git tag -l "v$version-$target.*" | sed "s/.*\.//" | sort -n | tail -n1)
tag=v$version-$target.$((${highest:-0} + 1))
git tag -a "$tag" -m "Walrust $version for $target"
echo "Tagged $tag"
if [[ -n ${PUSH:-} ]]; then
    git push --atomic "$PUSH" "$branch" "$tag"
else
    echo "To release: git push --atomic <remote> $branch $tag"
fi
