# Valley sound sources

Original non-musical environmental and contact sounds generated with OpenAI
Codex Sound (audiogen), 26 December 2026, for this project. No recordings,
music, speech, or third-party sample libraries were used.

Selected from the original stereo 48 kHz takes: current, brook, shower,
shingles, gale, crickets, morning, trail, joinery, blows, and wood break.
Two isolated morning calls, two soft foot contacts, two mallet contacts,
one shield impact, and one short wood failure are trimmed independently.
Only sounds bound in `../sounds.json` are shipped.

Edits: mono 24 kHz signed 16-bit PCM WAV; high-pass 70–700 Hz as appropriate,
low-pass 2.1–9 kHz, loudness normalization with −5 dB true-peak headroom,
and short endpoint fades. The mixer calibrates RMS before use, resamples
to the device rate, overlaps long loops at different periods, and spaces
the isolated bird calls by 38–94 seconds. Gains and bindings are data.
Total embedded WAV size: 4,773,736 bytes.
