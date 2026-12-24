#!/bin/bash
# A new game on a revision whose own script is stand-to, begun after a strike,
# in which one of the guards then falls. Usage: make.sh <binary> <out dir>
set -eu
bin=$1; out=$2; here=$(cd "$(dirname "$0")" && pwd)
export STRATEGY_DRIVE_CACHE=$out/cache
root=$out/cache/strategy-engine/revisions
mkdir -p "$root/guards"
cp scenes/river.jsonl "$root/guards/plan.jsonl"
{ cat assets/scripts/stand-to.luau; echo '-- of its own'; } > "$root/guards/rules.luau"
echo '{"op":"describe_scenario","revision":"guards"}' | "$bin" --scenario "$root" | jq -e .manifest > "$root/guards/manifest.json"
STRATEGY_DRIVE_HZ=10 "$bin" --drive < "$here/guards.jsonl" > "$out/replies.jsonl"
n=0; jq -r 'select(.png_base64)|.png_base64' "$out/replies.jsonl" | while read -r p; do n=$((n+1)); echo "$p" | base64 -d > "$out/look$n.png"; done
jq -c 'select(.png_base64 or .editor_error or .error)|[.traffic.tick,.script.began.revision,.script.running.name,.script.as_began,.editor_error,.error,(.valley.harm|length)]' "$out/replies.jsonl"
