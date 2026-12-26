#!/usr/bin/env bash
set -eu
root=$HOME/hands-on-quiet26
for scene in opening-01 opening-03 narrow-01 narrow-03 min-shortage-01 crowded-01 interact-05 day-07; do
  magick \( "$root/base/$scene.png" -background '#1b2427' -gravity north -splice 0x28 -font Adwaita-Mono -fill '#e1d7c2' -pointsize 14 -annotate +0+5 'Exact base 5a142fc' \) \( "$root/fix/$scene.png" -background '#1b2427' -gravity north -splice 0x28 -font Adwaita-Mono -fill '#e1d7c2' -pointsize 14 -annotate +0+5 'Fixed settlement UI' \) +append "$root/fix-$scene-AB.png"
done
magick \( "$root/base/min-shortage-01.png" -background '#1b2427' -gravity north -splice 0x28 -font Adwaita-Mono -fill '#e1d7c2' -pointsize 14 -annotate +0+5 'Base: four alerts' \) \( "$root/after/min-shortage-01.png" -background '#1b2427' -gravity north -splice 0x28 -font Adwaita-Mono -fill '#e1d7c2' -pointsize 14 -annotate +0+5 'First UI: three alerts' \) \( "$root/fix/min-shortage-01.png" -background '#1b2427' -gravity north -splice 0x28 -font Adwaita-Mono -fill '#e1d7c2' -pointsize 14 -annotate +0+5 'Fixed UI: four clickable alerts' \) +append "$root/fix-min-shortage-ABC.png"
magick "$root/base/opening-01.png" -crop 450x300+450+90 +repage "$root/base/fix-detail.png"
magick "$root/fix/opening-01.png" -crop 450x300+450+90 +repage "$root/fix/detail.png"
magick "$root/base/fix-detail.png" "$root/fix/detail.png" +append "$root/fix-detail-AB.png"
