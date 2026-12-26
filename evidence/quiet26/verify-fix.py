import hashlib, json, pathlib
root = pathlib.Path.home()/'hands-on-quiet26'
fields = ['world','traffic','environment','minute','playing','speed','selected','carrier','unmet','replay_state','editor_error','error','script','people','groups','roads']
receipt = {'base': (root/'base/source.txt').read_text().strip(), 'head': (root/'fix/source.txt').read_text().strip(), 'traces': {}}
for name in ['opening','interact','narrow','min-shortage','crowded','day']:
    versions = {}
    for version in ['base','fix']:
        frames = [json.loads(line) for line in (root/version/(name+'.jsonl')).open()]
        for i, frame in enumerate(frames):
            assert frame.get('result') != 'error' and not frame.get('editor_error'), (version,name,i)
            script = frame.get('script') or {}
            assert not script.get('failed') and not script.get('refused') and not script.get('order_refused'), (version,name,i)
        state = [{k: f.get(k) for k in fields} for f in frames]
        versions[version] = {'replies':len(frames),'simulation_and_result_sha256':hashlib.sha256(json.dumps(state,sort_keys=True,separators=(',',':')).encode()).hexdigest(),'errors':0}
    assert versions['base'] == versions['fix'], name
    receipt['traces'][name] = {'hz':4 if name == 'day' else 10,'matched':True,'versions':versions}
for name in ['min-shortage','crowded']:
    frame = json.loads((root/'fix'/(name+'-01.json')).read_text())
    labels = [s for s,_ in frame['labels']]
    hungry = [n for n in frame['traffic']['supply']['needs'] if n['lacked']]
    needed = [s for s in labels if s.startswith('House ') and ' · needs ' in s]
    assert len(needed) == len(hungry), (name,needed,hungry)
    receipt['traces'][name]['visible_named_shortages'] = needed
(root/'fix/verification.json').write_text(json.dumps(receipt,indent=2)+'\n')
print('Fixed exact-release A/B verified:',sum(t['versions']['fix']['replies'] for t in receipt['traces'].values()),'replies; all hungry places named in minimum and crowded captures')
