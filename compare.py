import hashlib, json, pathlib, subprocess, sys
root = pathlib.Path.home() / 'hands-on-craft26'
after_folder = sys.argv[1] if len(sys.argv) > 1 else 'after'
out = root / 'evidence'
out.mkdir(exist_ok=True)
manifest = []
cost = []
for trace, folder in [('views', 'stills'), ('detail', 'detail')]:
    frames = []
    for version in ['base', 'after']:
        frames.append([json.loads(l) for l in (root/('base' if version == 'base' else after_folder)/f'{trace}.jsonl').read_text().splitlines()])
    for n, (b, a) in enumerate(zip(*frames)):
        assert not a.get('editor_error'), (trace, n, a.get('editor_error'))
        assert not a.get('error'), (trace, n, a.get('error'))
        for field in ['camera', 'minute', 'cutaway', 'traffic', 'roads', 'speed', 'selected']:
            assert a.get(field) == b.get(field), (trace, n, field)
    shots = [[f for f in fs if 'png_base64' in f] for fs in frames]
    for i, (b, a) in enumerate(zip(*shots)):
        row = {'trace':trace,'shot':i,'camera':a['camera'],'minute':a['minute'],'size':a['size']}
        for version in ['base', 'after']:
            source = root/('base' if version == 'base' else after_folder)/folder/f'{i:02d}.png'
            name = f'{version}-{trace}-{i:02d}.png'
            (out/name).write_bytes(source.read_bytes())
            row[version] = {'file':name,'sha256':hashlib.sha256(source.read_bytes()).hexdigest()}
        manifest.append(row)
        cost.append({'trace':trace,'shot':i,**{v:{k:f['stats'][k] for k in ['draw_calls','triangles','scene_vertex_bytes','scene_index_bytes','estimated_renderer_bytes']} for v,f in [('base',b),('after',a)]}})
(out/'manifest.json').write_text(json.dumps(manifest,indent=2))
(out/'cost.json').write_text(json.dumps(cost,indent=2))
subprocess.run(['magick','montage',str(out/'base-views-01.png'),str(out/'after-views-01.png'),'-tile','2x1','-geometry','+0+0',str(out/'opening-ab.png')],check=True)
for kind, indices in [('store',(0,2)),('bakery',(4,6)),('mill',(11,13))]:
    paths=[]
    for i in indices:
        for version in ['base','after']:
            path = root/f'{kind}-{i}-{version}.png'
            subprocess.run(['magick',str(out/f'{version}-detail-{i:02d}.png'),'-crop','400x320+380+160','+repage',str(path)],check=True)
            paths.append(str(path))
    sheet=out/f'{kind}-ab.png'
    subprocess.run(['magick','montage',*paths,'-tile','2x2','-geometry','+0+0',str(sheet)],check=True)
    subprocess.run(['magick',str(sheet),'-colorspace','Gray',str(out/f'{kind}-ab-gray.png')],check=True)
    for path in paths:
        pathlib.Path(path).unlink()
print('Matched camera, clock, traffic, roads and selection in every frame; native sheets and cost.json:', out)
