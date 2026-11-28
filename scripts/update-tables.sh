#!/usr/bin/env bash
# The table job of PLAN § 3.4: build the distro tables again from live repository metadata, and
# commit them if they changed. Run it by hand before a release. It never pushes.
#
# A table is rewritten when its repositories published a new revision, not when only the date
# would change. Nothing is committed if the generator or the tests fail.
set -euo pipefail
cd "$(dirname "$0")/.."

if [[ -n $(git status --porcelain -- data/distros) ]]; then
    echo "update-tables: data/distros has uncommitted changes" >&2
    exit 1
fi

cargo xtask data

if [[ -z $(git status --porcelain -- data/distros) ]]; then
    echo "update-tables: nothing changed, nothing committed"
    exit 0
fi

# The tables are built into the tool.
cargo test --quiet

git add -- data/distros
git commit --quiet -m "chore: regenerate the distro tables" -- data/distros
echo "update-tables: committed $(git rev-parse --short HEAD)"
git show --stat --format= HEAD
