#!/usr/bin/env bash
set -eu
root=$HOME/hands-on-quiet26
for trace in opening interact narrow min-shortage crowded day; do
  source=$root/$trace.jsonl
  size=1160x740
  hz=10
  if [ "$trace" = day ]; then source=tests/traces/live-day.jsonl; hz=4; fi
  case $trace in narrow|min-shortage|crowded) size=790x590 ;; esac
  STRATEGY_DRIVE_SIZE=$size STRATEGY_DRIVE_HZ=$hz STRATEGY_DRIVE_CACHE=$root/cache-final-fix-$trace "$root/fix/strategy-engine" --drive < "$source" > "$root/fix/$trace.jsonl" 2> "$root/fix/$trace.log"
  python "$root/extract.py" "$root/fix" "$trace"
  python "$root/compare.py" "$root/base" "$root/fix" "$trace"
done
bash "$root/make-fix-sheets.sh"
