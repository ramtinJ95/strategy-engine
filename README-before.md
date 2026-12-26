# Listening valley: measured evidence

Engine source: [`9b7837bf6a45cf8f5399b030bd6874dfb2e256c0`](https://github.com/ramtinJ95/strategy-engine/commit/9b7837bf6a45cf8f5399b030bd6874dfb2e256c0).
This evidence-only branch contains no engine source changes.

The default streamed valley, no fixture or startup file, was driven at 10 Hz.
Measurements below are from the original **48 kHz mono, signed 16-bit** WAVs
returned by `--drive listen`: RMS is `10 log10(mean(sample²))`, peak is the
largest absolute decoded sample, full scale is 1. Zero power is JSON `null`.
All reported audio faults were zero. These are measurements, not a listening
review or a claim that the audio has been auditioned.

The linked WAVs are complete **24 kHz mono PCM listening exports**, downsampled
without changing gain to keep this evidence branch compact (4.03 MB total).
They preserve excerpt duration. Their separately measured levels and the
original/export SHA-256 values are in [export metrics](metrics/exports.json).
The table and primary metrics refer to the original 48 kHz outputs.

## Representative audio

| Excerpt | Duration | RMS dBFS | Peak |
| --- | ---: | ---: | ---: |
| [River, longer than its source loops](audio/environment-01.wav) | 24 s | -26.98 | 0.39407 |
| [Open rain, river held off](audio/environment-03.wav) | 4 s | -30.19 | 0.38681 |
| [The same rain under a roof](audio/environment-04.wav) | 4 s | -39.50 | 0.10260 |
| [That roof lifted only for the camera](audio/environment-05.wav) | 4 s | -39.19 | 0.09985 |
| [Wind, rain and river held off](audio/environment-06.wav) | 4 s | -38.47 | 0.05713 |
| [Night countryside, longer than its source loop](audio/environment-08.wav) | 20 s | -52.23 | 0.01788 |
| [Nearby movement, gate contacts and failure](audio/actions-00.wav) | 8 s | -45.28 | 0.08752 |
| [Actual repair at settlement span 72 m](audio/actions-03.wav) | 8 s | -48.70 | 0.08368 |
| [The repair ending at close span 23 m](audio/actions-05.wav) | 8 s | -37.76 | 0.38998 |

## Traces and observations

- [Environment input](traces/live-listening.jsonl), [compact replies](results/environment.jsonl), [original-WAV metrics](metrics/environment.json).
- [Contact/work input](traces/live-listening-actions.jsonl), [compact replies](results/actions.jsonl), [original-WAV metrics](metrics/actions.json).

The compact replies retain each input line, camera, environment time, playback,
sound report, delivery tick, work phase and breaches, omitting image/audio
base64 and unrelated detailed census/geometry fields. `levels_db` reports
source targets before master gain, not instantaneous WAV RMS; sparse calls
can be between calls while their target remains nonzero.

The opening six seconds produced 12 step cues. Pausing left their count
unchanged through the environmental comparisons. Hiding the HUD preserved the
river's target levels and ongoing output. Open/roof rain differed by 9.31 dB
RMS; lifting the roof preserved the physical-cover target levels. The final
second after master-off was digital zero. Distant and overview river targets
were respectively 14.44 and 10.97 dB below the bridge target.

The first contact excerpt produced 16 step cues, 3 impacts and 1 actual part
failure. Counts remained unchanged through its paused tail and through eight
seconds while the camera was away and the other leaf was attacked. That away
excerpt was digital zero. Actual running repair produced 4 work cues over
eight seconds; pause produced none. The closer excerpt added one work cue
before the repair ended. These are observed counts, not pinned test budgets.

Reproduce from the source head with its matching `dispatch-check` beside it:

```sh
STRATEGY_DRIVE_HZ=10 "$bin" --drive < traces/live-listening.jsonl > environment.jsonl
STRATEGY_DRIVE_HZ=10 "$bin" --drive < traces/live-listening-actions.jsonl > actions.jsonl
```

For isolated state, set `STRATEGY_DRIVE_CACHE` to an absolute scratch directory.
Decode each `wav_base64` in reply order. Original local outputs, full replies,
metrics and exact source-head binaries are under `~/hands-on-sound26/` on the
test host; [release hashes](release-sha256.txt) identify that immutable pair.

## Verification

See [check results](checks/summary.md) and its logs. No native audio playback,
extra agents, game-policy changes, save changes or Final-gate tick were used.
