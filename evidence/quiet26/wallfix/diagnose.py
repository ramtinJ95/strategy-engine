import json, pathlib
root = pathlib.Path.home()/'hands-on-quiet26/wallfix'
lines = [json.loads(s) for s in pathlib.Path('tests/traces/live-wall-tools.jsonl').read_text().splitlines()]
diagnostic = []
for line in lines:
    diagnostic.append(line)
    if line.get('label') == 'Reopen gate' or line.get('op') == 'world_pointer' and line.get('id') == 'wall1':
        diagnostic.append({'op':'capture'})
(root/'diagnostic.jsonl').write_text(''.join(json.dumps(s)+'\n' for s in diagnostic))
for version in ['first','qlast']:
    path = root/version/'original.jsonl'
    if not path.exists(): continue
    frames = [json.loads(s) for s in path.read_text().splitlines()]
    print(version,'replies',len(frames))
    for i, (action, frame) in enumerate(zip(lines,frames)):
        if action.get('label') in ['Reopen gate','Remove wall'] or action.get('id') == 'wall1' or frame.get('result') == 'error':
            print(i,action,'selected=',frame.get('selected'),'error=',frame.get('editor_error') or frame.get('error'))
