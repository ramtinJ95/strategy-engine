import base64
import json
import os
import pathlib
import subprocess
import sys

root = pathlib.Path(__file__).parent
binary, label, trace = sys.argv[1:]
out = root / label
out.mkdir(exist_ok=True)
env = dict(os.environ, STRATEGY_DRIVE_HZ="10", XDG_CACHE_HOME=str(root / "cache"), XDG_DATA_HOME=str(root / "data"))
commands = pathlib.Path(trace).read_text()
args = [binary, "--drive"]
if os.environ.get("STRATEGY_EVIDENCE_SCENE"):
    args.append(os.environ["STRATEGY_EVIDENCE_SCENE"])
with (out / "stderr.txt").open("w") as errors:
    result = subprocess.run(args, input=commands, text=True, stdout=subprocess.PIPE, stderr=errors, env=env)
frames = []
for line in result.stdout.splitlines():
    reply = json.loads(line)
    if "png_base64" in reply:
        path = out / ("capture-%02d.png" % len(list(out.glob("capture-*.png"))))
        path.write_bytes(base64.b64decode(reply.pop("png_base64")))
        reply["capture_file"] = path.name
    frames.append(reply)
(out / "replies.jsonl").write_text("".join(json.dumps(f) + "\n" for f in frames))
print(label, "exit", result.returncode, "replies", len(frames), "captures", len(list(out.glob("*.png"))), flush=True)
for i, frame in enumerate(frames):
    if frame.get("editor_error") or frame.get("error"):
        print("ERROR", i, frame.get("editor_error"), frame.get("error"))
if frames:
    print(json.dumps({k: frames[-1].get(k) for k in ["camera", "labels", "selected", "stats"]}))
sys.exit(result.returncode)
