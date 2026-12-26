import base64, json, pathlib, sys
folder = pathlib.Path(sys.argv[1])
name = sys.argv[2]
count = 0
for i, line in enumerate((folder / (name + '.jsonl')).open()):
    row = json.loads(line)
    if row.get('editor_error') or row.get('result') == 'error':
        print(i, row.get('editor_error', row))
    if row.get('png_base64'):
        count += 1
        path = folder / f'{name}-{count:02}.png'
        path.write_bytes(base64.b64decode(row.pop('png_base64')))
        path.with_suffix('.json').write_text(json.dumps(row, indent=2))
        print(path, row.get('camera'), row.get('minute'))
