# Partial construction piles

Source fix: [7cc54e6dd1f9d29ae2dc419dee1a1c1a9dc24474](https://github.com/ramtinJ95/strategy-engine/commit/7cc54e6dd1f9d29ae2dc419dee1a1c1a9dc24474).
One visual follow-up from #482; the issue remains open.

![Fixed-camera comparison](comparison.png)

## Default streamed valley, roofs on

Camera: target `[110,13]`, span `72`, yaw `247.5`, tilt `60`.
The ordered palisade needs eleven timber. Engine deliveries advance 0 → 1 → 2,
at ticks 7, 7327, 7375. No delivery amounts, rules, queries or HUD layout change.

| Delivered | Before | After |
| --- | --- | --- |
| 0/11 | [still](before-0.png) | [still](after-0.png) |
| 1/11 | [still](before-1.png) | [still](after-1.png) |
| 2/11 | [still](before-2.png) | [still](after-2.png) |

The old strip hides the first delivery; the new strip fills a fraction of the
first cell. At two delivered it fills one cell and part of the next. Zero stays
hollow. Fractional cells keep a visible gap until complete; different goods keep
their existing colours and cells. Up to eight units still use exact unit marks.

[Engine counts](engine-counts.json) contain matching before/after request counts,
work state, ticks, camera and cutaway. The before artifact is the release present
at task start, SHA-256 `74725d3ef2068458b521277a5812883177be919f47325355968a04f727e73e77`.

## Replay

Run the release engine with its matching `dispatch-check` beside it:

```sh
STRATEGY_DRIVE_HZ=10 /path/to/strategy-engine --drive < partial-pile.jsonl > replies.jsonl
```

The trace advances ordinary engine frames until each drop, then pauses and
captures it; no wall-clock waits, fixtures or new controls. Captures contain
`png_base64`. Compare the construction request in `traffic.supply.requests` with
the pile; the first drop is tick 7327, the second tick 7375.

## Player decision (not implemented)

Whether to let carriers keep supplying a repair or call them to the gate.
This fix only makes their actual delivery progress readable.
