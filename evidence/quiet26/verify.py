import hashlib, json, pathlib
root = pathlib.Path.home() / 'hands-on-quiet26'
fields = ['world', 'traffic', 'environment', 'minute', 'playing', 'speed', 'selected', 'carrier', 'unmet', 'replay_state', 'editor_error', 'error', 'script', 'people', 'groups', 'roads']
receipt = {'base': (root/'base/source.txt').read_text().strip(), 'head': (root/'after/source.txt').read_text().strip(), 'traces': {}}
for name in ['opening', 'interact', 'narrow', 'day']:
    versions = {}
    for version in ['base', 'after']:
        frames = [json.loads(line) for line in (root/version/(name+'.jsonl')).open()]
        for i, frame in enumerate(frames):
            assert frame.get('result') != 'error', (version, name, i, frame)
            assert not frame.get('editor_error'), (version, name, i, frame.get('editor_error'))
            script = frame.get('script') or {}
            assert not script.get('failed') and not script.get('order_refused') and not script.get('refused'), (version, name, i, script)
        state = [{k: f.get(k) for k in fields} for f in frames]
        digest = hashlib.sha256(json.dumps(state, sort_keys=True, separators=(',', ':')).encode()).hexdigest()
        versions[version] = {'replies': len(frames), 'simulation_and_result_sha256': digest, 'errors': 0}
    assert versions['base'] == versions['after'], (name, versions)
    receipt['traces'][name] = {'hz': 4 if name == 'day' else 10, 'size': [790,590] if name == 'narrow' else [1160,740], 'matched': True, 'versions': versions}
(root/'verification.json').write_text(json.dumps(receipt, indent=2)+'\n')
print(json.dumps(receipt, indent=2))
