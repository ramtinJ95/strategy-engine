import json, pathlib, subprocess
root = pathlib.Path.home()/'hands-on-quiet26'
work = root/'wallfix'
read = lambda path: [json.loads(s) for s in path.read_text().splitlines()]
first = read(work/'first/original.jsonl')
old = read(work/'qlast/original.jsonl')
new = read(work/'after/original.jsonl')
assert len(first) == len(old) == len(new) == 77
assert first[69]['selected'] == 'wall1' and old[69]['selected'] == 'plot7' and new[69]['selected'] == 'wall1'
assert old[71]['result'] == 'error' and all(f.get('result') != 'error' and not f.get('editor_error') for f in new)
assert new[71].get('selected') is None and 'wall1-gate1' not in new[71]['roads']['gates'] and 'wall1-gate1' in new[-1]['roads']['gates']
records = json.loads((work/'after/pin-clicks.json').read_text())
assert len(records) == 43 and all(r['selected'] == r['expected'] for r in records)
locality = []
for profile,label,before in [('opening','House 7',root/'fix/opening-01.json'),('minimum','House 9',root/'fix/narrow-01.json')]:
    frame = json.loads(before.read_text())
    old_at = next(at for s,at in frame['labels'] if s == label)
    row = next(r for r in records if r['profile'] == profile and r['label'] == label)
    locality.append({'profile':profile,'label':label,'qlast':old_at,'current':row['at']})
(work/'after/locality.json').write_text(json.dumps(locality,indent=2)+'\n')
receipt = {'head':(work/'after/source.txt').read_text().strip(),'old_head':(work/'qlast/source.txt').read_text().strip(),'unchanged_wall_trace':{'replies':77,'old_selected_at_wall_click':'plot7','new_selected_at_wall_click':'wall1','remove_and_undo':True,'errors':0},'physical_pin_clicks':43,'all_selected_expected':True,'locality':locality}
(work/'after/verification.json').write_text(json.dumps(receipt,indent=2)+'\n')
pairs = [('reopened',work/'qlast/diagnostic-11.png',work/'after/diagnostic-11.png'),('wall-click',work/'qlast/diagnostic-12.png',work/'after/diagnostic-12.png'),('opening',root/'fix/opening-01.png',work/'after/pins-opening.png'),('minimum',root/'fix/narrow-01.png',work/'after/pins-minimum.png'),('crowded',root/'fix/crowded-01.png',work/'after/pins-crowded.png')]
for name,a,b in pairs:
    command = ['magick']
    for path,title in [(a,'Before: 965afd4c'),(b,'After: scene-pick-safe local pins')]:
        command += ['(',str(path),'-background','#1b2427','-gravity','north','-splice','0x28','-font','Adwaita-Mono','-fill','#e1d7c2','-pointsize','14','-annotate','+0+5',title,')']
    command += ['+append',str(root/('wallfix-'+name+'-AB.png'))]
    subprocess.run(command,check=True)
print(json.dumps(receipt,indent=2))
