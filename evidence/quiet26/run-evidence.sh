#!/usr/bin/env bash
set -u
root=$HOME/hands-on-quiet26
bin=$root/after/strategy-engine
for trace in opening interact narrow day; do
  source=$root/$trace.jsonl
  size=1160x740
  hz=10
  if [ "$trace" = day ]; then source=tests/traces/live-day.jsonl; hz=4; fi
  if [ "$trace" = narrow ]; then size=790x590; fi
  STRATEGY_DRIVE_SIZE=$size STRATEGY_DRIVE_CACHE=$root/cache-final-$trace STRATEGY_DRIVE_HZ=$hz "$bin" --drive < "$source" > "$root/after/$trace.jsonl" 2> "$root/after/$trace.log"
  echo "$trace drive exit=$?"
  python "$root/extract.py" "$root/after" "$trace"
  python "$root/compare.py" "$root/base" "$root/after" "$trace"
done
for scene in opening-01 opening-03 interact-05 narrow-01 narrow-03; do
  magick \( "$root/base/$scene.png" -background '#1b2427' -gravity north -splice 0x28 -font Adwaita-Mono -fill '#e1d7c2' -pointsize 14 -annotate +0+5 'Base 5a142fc' \) \( "$root/after/$scene.png" -background '#1b2427' -gravity north -splice 0x28 -font Adwaita-Mono -fill '#e1d7c2' -pointsize 14 -annotate +0+5 'Settlement hierarchy' \) +append "$root/$scene-AB.png"
done
for version in base after; do
  magick "$root/$version/opening-01.png" -crop 360x245+455+185 +repage "$root/$version/detail.png"
done
magick "$root/base/detail.png" "$root/after/detail.png" +append "$root/detail-AB.png"
magick \( "$root/base/opening-02.png" -crop 1160x650+0+0 +repage \) \( "$root/after/opening-02.png" -crop 1160x650+0+0 +repage \) -compose difference -composite -threshold 0 -format 'Bare scene changed fraction: %[fx:mean]\n' info:
