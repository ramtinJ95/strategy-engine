#!/bin/bash
# Two revisions of one plan that is not the bundled one: load a's save in b.
# Usage: heading.sh <binary> <out dir>
set -eu
bin=$1; out=$2; here=$(cd "$(dirname "$0")" && pwd)
export STRATEGY_DRIVE_CACHE=$out/cache
root=$out/cache/strategy-engine/revisions
for name in a b; do
  mkdir -p "$root/$name"
  jq -c '.recipe.trees=200' scenes/river.jsonl > "$root/$name/plan.jsonl"
  echo "{\"op\":\"describe_scenario\",\"revision\":\"$name\"}" | "$bin" --scenario "$root" | jq -e .manifest > "$root/$name/manifest.json"
done
STRATEGY_DRIVE_HZ=10 "$bin" --drive < "$here/heading.jsonl" > "$out/replies.jsonl"
n=0; jq -r 'select(.png_base64)|.png_base64' "$out/replies.jsonl" | while read -r p; do n=$((n+1)); echo "$p" | base64 -d > "$out/heading$n.png"; done
jq -c 'select(.png_base64 or .editor_error or .error)|[.traffic.tick,.script.began,.editor_error,.error]' "$out/replies.jsonl"
