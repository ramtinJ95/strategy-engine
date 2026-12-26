# Combined correction: exact final merged head

Source **d62870f9cec293ac0c62824a113b5b8173dfd6ba**: audio correction
`98290d6a263c05191b5cb355eeb407b9bce5e275`, then the explicitly authorized
one-time merge of main `38fd0beb1745d18c19b04ca1f67ad7b6562ca4f3`.
Only the adjacent survey type-alias conflict was resolved: the expanded
`LevelsKey` and all incoming pin/road/other caches were retained. The authorized
`assets/audio` NON_BAKE entry prevents audio/README edits invalidating the
valley bake; native `include_bytes!` dependencies remain in Cargo's depfile.

All statements here are measurements or source/control checks, not a listening
review. Owner audition remains separate. Primary metrics describe original
48 kHz mono 16-bit driver WAVs. Linked WAVs are complete, gain-unchanged 24 kHz
PCM listening exports; [their own metrics](metrics/exports.json) are separate.

## Visibility: the observation-policy distinction

The review's same-site leak was reproducible. The **unchanged committed action
trace's camera at yaw 247.5** looks at an open `leaf_a` behind its own `jamb_a`.
During investigation its aim ray met the jamb at 0.96999, before the leaf at
0.98247. Allowing any hit on the same site had announced an unobserved part.
That camera now correctly produces **zero hostile impact/break cues**. It is
not a visible-contact regression being hidden by a relaxed trace.

The policy is **observability of the actual named struck part**, not merely
its site's centre or silhouette. The physical strike point must be on screen;
real surfaces of that same part must have an unobstructed ray. Other parts of
the same site block it. A partly visible struck part may sound; a different
visible part does not authorize it. The pre-strike model/point is retained
briefly through page replacement, so a visible failure remains audible.

In [the additional exposed-side trace](traces/visible-gate.jsonl), Q is held
20 frames while paused (yaw 133.5). The same leaf is now observable: **3 impacts
and 1 break**, with no further cues paused or during the offscreen attack.
The original committed input was replayed unchanged; both traces and replies
are published. The shared geometry test also verifies front-part visibility,
same-model obstruction of the back part, and a missed/off-target ray.

- [Unchanged committed action input](traces/live-listening-actions.jsonl) / [replies](results/live-listening-actions.jsonl)
- [Exposed-side input](traces/visible-gate.jsonl) / [replies](results/visible-gate.jsonl)
- [Default-mix exposed gate and repair](traces/defaults-visible.jsonl) / [replies](results/defaults-visible.jsonl)

## Actual final-build outputs

| Case | Measured result | WAV |
| --- | --- | --- |
| Opening / settlement river | target **5.04 dB lower**; close perspective retains surveyed force | [opening](audio/live-listening-00.wav), [24 s river](audio/live-listening-01.wav) |
| Open bridge deck | rain target -27.20 dB, **no roof**; 5 s RMS -29.29 dBFS | [bridge](audio/shelter-00.wav) |
| Real building / cutaway | roof target remains -37.92 dB; no false exposure | [roof](audio/shelter-02.wav), [cutaway](audio/shelter-03.wav) |
| Real shelter loss | vacating the building removes cover; rain target -27.20 dB | [loss](audio/shelter-06.wav) |
| Master off / volume zero | last nonzero **49.92 / 49.90 ms**, then digital zero | [off](audio/mute-01.wav), [zero](audio/mute-03.wav) |
| Visible isolated contact | 3 impacts +1 break; RMS -41.94 dBFS, peak 0.142 | [contact](audio/visible-gate-00.wav) |
| Hidden original camera | no hostile contact cues; friendly movement remains | [hidden leaf](audio/live-listening-actions-00.wav) |
| Actual defaults, visible gate | 3 impacts +1 break; RMS -35.28 dBFS, peak 0.165 | [default gate](audio/defaults-visible-00.wav) |
| Actual defaults, running repair | 4 work cues /8 s; RMS -33.57 dBFS, peak 0.157 | [default repair](audio/defaults-visible-03.wav) |
| Actual defaults, close repair ending | +1 work cue before completion; RMS -27.95 dBFS, peak 0.539 | [close repair](audio/defaults-visible-05.wav) |
| Muted live attack, paused unmute | no played/queued danger cues | [unmuted pause](audio/muted-gate-01.wav) |

Work and danger gains are up about 4 dB; footstep gain/cadence is unchanged.
Nine final-build traces completed without command errors or audio faults.
All tested WAVs stayed below 0.95 peak. Roof removal leaving an upper floor
remains sheltered; cutaways remain purely visual; actual building removal
loses shelter. No editor Break sound or UI token/bell was added.

## Shared-path cost, correctness and outcome

`Mix::pass` still advances the same sample clocks, cue consumption, resampling
and filters at the same rate as `fill`. It only skips the unobserved final
limiter/tanh output. The named mixer test verifies exact pass/listen state
parity, full-input headroom, final master scaling and quick zero without
changing the slower source fades or replaying muted cues.

960 paused frames on this host: final head **2.293 s at 4 Hz / 0.978 s at 60 Hz**;
the previous pinned release measured 3.917 /1.248 s in this run. These are warm
whole-driver timings, not isolated sample costs, and the final head includes
the authorized main merge. Sample-linear work remains; no risky fast-forward,
alternate driver mixer, lower rate or relaxed trace/test was introduced.
[Timing records](metrics/perf.json).

The same default action sequence on pinned old `9b7837bf` and the final head
had identical **traffic, clock minute, playback and breaches at every reply**.
[Recorded comparison](metrics/outcome-comparison.json). Owner handles the full
main/integration gates and paired siege replay; no full batch was rerun here.

## Checks on this actual final head

All Cargo commands used the lane's light/heavy lock and its own target dir.
Passed: [fmt](checks/fmt.log), [all-target clippy with warnings denied](checks/clippy.log),
[headless check](checks/headless.log), [locked release --bins](checks/release.log),
[named mixer](checks/mixer-test.log), [named weather](checks/weather-test.log),
[named activity/part visibility](checks/activity-test.log), and the GPU
[clock/roof key controls test](checks/key-controls-test.log). No full batch,
extra agents or native audio playback. [Release hashes](release-sha256.txt).
