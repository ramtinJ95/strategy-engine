import json, pathlib, sys
base, after, name = map(pathlib.Path, sys.argv[1:])
a = [json.loads(s) for s in (base / (str(name) + '.jsonl')).open()]
b = [json.loads(s) for s in (after / (str(name) + '.jsonl')).open()]
assert len(a) == len(b), (len(a), len(b))
fields = ['world', 'traffic', 'environment', 'minute', 'playing', 'speed', 'selected', 'carrier', 'unmet', 'replay_state', 'editor_error', 'error', 'script', 'people', 'groups', 'roads']
differences = [(i, f) for i, (x, y) in enumerate(zip(a, b)) for f in fields if x.get(f) != y.get(f)]
print(name, 'frames', len(a), 'simulation/result differences:', differences)
assert not differences
