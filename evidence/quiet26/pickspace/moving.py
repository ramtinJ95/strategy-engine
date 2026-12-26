import base64, json, math, os, pathlib, subprocess
root = pathlib.Path.home()/'hands-on-quiet26/pickspace'
env = dict(os.environ, STRATEGY_DRIVE_HZ='10', STRATEGY_DRIVE_CACHE=str(root/'cache-moving'))
records = []
with (root/'after/moving.log').open('w') as err, (root/'after/moving.jsonl').open('w') as out:
    p = subprocess.Popen([str(root/'after/strategy-engine'),'--drive'],stdin=subprocess.PIPE,stdout=subprocess.PIPE,stderr=err,text=True,env=env)
    def act(a):
        p.stdin.write(json.dumps(a)+'\n');p.stdin.flush()
        f = json.loads(p.stdout.readline());out.write(json.dumps(f)+'\n')
        assert f.get('result') != 'error' and not f.get('editor_error'), (a,f.get('error'))
        return f
    def agent(f): return next(a for a in f['traffic']['agents'] if a.get('person') == 'plot12.1')['position']
    def names(f):
        return {s:at for s,at in f['labels'] if (s.startswith('House ') or s in ['Watermill','Store','Watch gate']) and f['viewport'][0][1] <= at[1] <= f['viewport'][1][1]}
    for action in [json.loads(s) for s in pathlib.Path('tests/traces/live-carrier.jsonl').read_text().splitlines()[:4]]: act(action)
    act({'op':'pointer','at':[20,300],'action':'hover'})
    act({'op':'advance','frames':8})
    act({'op':'control','control':'speed','rate':1})
    frame = act({'op':'observe'})
    baseline = names(frame)
    first = agent(frame)
    previous = first
    for i in range(8):
        current = act({'op':'advance','frames':1})
        assert names(current) == baseline, ('nameplate moved while carrier walked',i)
        records.append({'tick':current['traffic']['tick'],'position':agent(current),'name_positions':names(current)})
        previous, frame = agent(frame), current
    position = agent(frame)
    assert position != first
    velocity = [x-y for x,y in zip(position,previous)]
    def project(f,point):
        c=f['camera']; yaw=math.radians(c['yaw']); tilt=math.radians(c['tilt']); scale=c['size'][0]/c['span']
        d=[point[0]-c['target'][0],point[1]-c['target_y'],point[2]-c['target'][1]]
        right=[math.cos(yaw),0,-math.sin(yaw)]
        up=[-math.sin(yaw)*math.sin(tilt),math.cos(tilt),-math.cos(yaw)*math.sin(tilt)]
        return [f['viewport'][0][0]+c['size'][0]/2+sum(a*b for a,b in zip(d,right))*scale, f['viewport'][0][1]+c['size'][1]/2-sum(a*b for a,b in zip(d,up))*scale]
    press = project(frame,[x+v for x,v in zip(position,velocity)])
    frame = act({'op':'pointer','at':press,'action':'press'})
    release = project(frame,[x+v for x,v in zip(agent(frame),velocity)])
    frame = act({'op':'pointer','at':release,'action':'release'})
    assert frame['carrier']['person']['id'] == 'plot12.1', ('moving person not picked',frame.get('selected'),frame.get('carrier'))
    capture = act({'op':'capture'})
    (root/'after/moving-picked.png').write_bytes(base64.b64decode(capture['png_base64']))
    receipt = {'moving_person':'plot12.1','selected':frame['carrier']['person']['id'],'labels_stable_frames':8,'labels_stable_count':len(baseline),'first_position':first,'last_position':position,'press':press,'release':release,'samples':records}
    (root/'after/stability.json').write_text(json.dumps(receipt,indent=2)+'\n')
    p.stdin.close();p.wait();assert p.returncode == 0
print('PASS: moving carrier physically picked during playback; all',len(baseline),'names steady for eight advancing frames')
