import base64, json, os, pathlib, subprocess
root = pathlib.Path.home()/'hands-on-quiet26/pickspace'
binary = root/'after/strategy-engine'
all_names = [(f'House {i}',f'plot{i+3}') for i in range(1,10)] + [('Store','plot1'),('Watermill','plot2'),('Watch gate','watch-gate1')]
hungry_names = [(f'House {i}',f'plot{i+3}') for i in [5,6,7,8]]
records = []
def profile(name,size,names,wide=False,busy=False,crowd=False):
    env = dict(os.environ, STRATEGY_DRIVE_SIZE=size, STRATEGY_DRIVE_HZ='10', STRATEGY_DRIVE_CACHE=str(root/('cache-pins-'+name)))
    with (root/'after'/('pins-'+name+'.log')).open('w') as err, (root/'after'/('pins-'+name+'.jsonl')).open('w') as transcript:
        p = subprocess.Popen([str(binary),'--drive'],stdin=subprocess.PIPE,stdout=subprocess.PIPE,stderr=err,text=True,env=env)
        def act(action):
            p.stdin.write(json.dumps(action)+'\n'); p.stdin.flush()
            row = json.loads(p.stdout.readline())
            transcript.write(json.dumps(row)+'\n')
            assert row.get('result') != 'error' and not row.get('editor_error'), (name,action,row.get('error'),row.get('editor_error'))
            return row
        frame = act({'op':'settle'})
        act({'op':'control','control':'speed','rate':0})
        if crowd:
            act({'op':'control','control':'group','people':['plot10.1','plot10.2','plot10.3','plot11.1','plot11.2','plot11.3'],'order':{'go':{'ground':[136,-14]}}})
        if busy:
            act({'op':'control','control':'speed','rate':4})
            if crowd: act({'op':'wait_for','until':{'state':'standing','agent':'plot11.3'},'max_frames':1800})
            act({'op':'wait_for','until':{'state':'shortage'},'max_frames':1800})
            act({'op':'control','control':'speed','rate':0})
            act({'op':'control','control':'set_time','minute':720})
        if wide:
            act({'op':'scroll','at':[580,360],'delta':-250})
        act({'op':'pointer','at':[20,300],'action':'hover'})
        act({'op':'settle'})
        frame = act({'op':'capture'})
        (root/'after'/('pins-'+name+'.png')).write_bytes(base64.b64decode(frame['png_base64']))
        if busy:
            for label,_ in names:
                assert any(s.startswith(label+' · needs') for s,_ in frame['labels']), (name,label,'hidden alert')
        for label,expected in names:
            viewport = frame['viewport']
            matches = [(s,at) for s,at in frame['labels'] if (s == label or s.startswith(label+' · ')) and viewport[0][1] <= at[1] <= viewport[1][1]]
            assert len(matches) == 1, (name,label,matches)
            at = matches[0][1]
            act({'op':'pointer','at':at,'action':'hover'})
            selected = act({'op':'pointer','at':at,'action':'click'})
            assert selected.get('selected') == expected, (name,label,expected,selected.get('selected'),at)
            records.append({'profile':name,'label':label,'at':at,'expected':expected,'selected':selected['selected']})
            act({'op':'key','key':'Escape'})
            act({'op':'pointer','at':[20,300],'action':'hover'})
            frame = act({'op':'advance','frames':2})
        p.stdin.close(); p.wait()
        assert p.returncode == 0, (name,p.returncode)
profile('opening','1160x740',all_names)
profile('minimum','790x590',all_names)
wide_names = [x for x in all_names if x[0] in ['House 1','House 9','House 4','House 6','Store','Watermill','Watch gate']]
profile('distance','1160x740',wide_names,wide=True)
profile('shortage','1160x740',hungry_names,busy=True)
profile('min-shortage','790x590',hungry_names,busy=True)
profile('crowded','790x590',hungry_names,busy=True,crowd=True)
assert len(records) == 43
(root/'after/pin-clicks.json').write_text(json.dumps(records,indent=2)+'\n')
print('PASS: 43 physical label-center pin clicks across opening, minimum, distance, shortage and crowded views')
