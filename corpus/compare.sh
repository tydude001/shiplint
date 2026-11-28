#!/bin/bash
# Compare `shiplint inspect` with reference.sh. With no arguments, run over corpus.toml:
# artifacts are fetched into the cache, checked against the release's SHA256SUMS.txt and then
# against the pinned sha256. With file arguments, compare those files instead.
#
# Needs: cargo, podman, jq, curl, python3 (for TOML). Nothing from an artifact is executed.
set -euo pipefail
export LC_ALL=C

here=$(cd "$(dirname "$0")" && pwd)
repo=$(dirname "$here")
cache=${SHIPLINT_CORPUS:-$HOME/.cache/shiplint-corpus}
image=localhost/shiplint-reference

fetch_corpus() {
    python3 -I -c '
import sys, tomllib
for a in tomllib.load(open(sys.argv[1], "rb"))["artifact"]:
    print(a["release"], a["file"], a["sha256"], sep="\t")
' "$here/corpus.toml" |
    while IFS=$'\t' read -r release file sha; do
        app=${release%/releases/tag/*}
        tag=${release##*/}
        dir=$cache/${app##*/}-${tag#v}
        mkdir -p "$dir"
        base=${release/\/releases\/tag\//\/releases\/download\/}
        [ -f "$dir/SHA256SUMS.txt" ] || curl -fsSL -o "$dir/SHA256SUMS.txt" "$base/SHA256SUMS.txt"
        [ -f "$dir/$file" ] || curl -fsSL -o "$dir/$file" "$base/$file"
        (cd "$dir" && awk -v f="$file" '$2 == f || $2 == "*" f' SHA256SUMS.txt | sha256sum -c --quiet --strict -) >&2
        echo "$sha  $dir/$file" | sha256sum -c --quiet --strict - >&2
        echo "$dir/$file"
    done
}

if [ $# -eq 0 ]; then
    list=$(fetch_corpus)
    mapfile -t files <<<"$list"
else
    files=("$@")
fi

(cd "$repo" && nice -n 19 cargo build --release --quiet)
podman build --quiet --arch amd64 -t "$image" -f "$here/Containerfile" "$here" >&2

out=$(mktemp -d)
trap 'rm -rf "$out"' EXIT
status=0
for file in "${files[@]}"; do
    file=$(realpath "$file")
    name=$(basename "$file")
    podman run --rm --network=none --security-opt label=disable \
        -v "$file:/in/$name:ro" -v "$here/reference.sh:/reference.sh:ro" \
        "$image" bash /reference.sh "/in/$name" >"$out/reference"
    "$repo/target/release/shiplint" inspect "$file" | jq -r -f "$here/canon.jq" >"$out/shiplint"
    # File and ELF records are sorted on both sides; relations keep their declared order.
    counts=$(cut -f1 "$out/reference" | sort | uniq -c | awk '{ printf "%s %s, ", $1, $2 }')
    if diff -u --label reference --label shiplint "$out/reference" "$out/shiplint"; then
        echo "0 diffs: $name (${counts%, })"
    else
        echo "DIFFERS: $name"
        status=1
    fi
done
exit $status
