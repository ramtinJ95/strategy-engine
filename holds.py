"""Holds of a rule that asks for sight, at a window's pace. Args: binary."""
import json,subprocess,sys,time,os
def src(n,point):
    args=', 128, -31' if point else ''
    return f"""--!strict
return {{
  version = 1,
  every = 60,
  tick = function(event, ask, order)
    local asked, last = 0, nil :: string?
    while asked < {n} do
      for _, one in ask.people() do
        if asked < {n} and one.home and one.home ~= last then
          last = one.home
          ask.sight(one.id{args})
          asked += 1
        end
      end
    end
  end,
}}
"""
p=subprocess.Popen([sys.argv[1],'--drive'],stdin=subprocess.PIPE,stdout=subprocess.PIPE,text=True,env=dict(os.environ))
def s(**k):
    p.stdin.write(json.dumps(k)+'\n'); p.stdin.flush()
    d=json.loads(p.stdout.readline())
    if d.get('editor_error') or (d.get('script') or {}).get('failed'): print('ERR',d.get('editor_error'),(d.get('script') or {}).get('failed'))
    return d
c=lambda control,**k: s(op='control',control=control,**k)
s(op='settle'); c('speed',rate=0)
for i in range(5): c('put_person',kind='stranger',at=[112+3*i,3]); s(op='settle')
wall=0
c('lay_wall',points=[[116,-60],[116,-36],[116,-6]],openings=[[116,-27]],kit='palisade'); s(op='settle')
print('load',os.getloadavg())
for n in (0,28,0,5,1):
    c('apply_script',script=dict(source=src(n,False))); s(op='settle')
    s(op='window_pace',on=True)
    for what in ('new layout','same layout'):
        if what=='new layout':
            s(op='window_pace',on=False); c('speed',rate=0)
            c('gate',id='wall1-gate1',action='close' if wall%2==0 else 'open'); wall+=1; d=s(op='settle')
            s(op='window_pace',on=True)
        c('speed',rate=4)
        d=s(op='advance',frames=1); t0=time.time(); k0=d['traffic']['tick']; held=[]; run=0; fr=0
        while time.time()-t0<5:
            d=s(op='advance',frames=1); fr+=1; h=(d.get('script') or {}).get('hearing_ms')
            if h is None:
                if run: held.append(run)
                run=0
            else: run=max(run,h)
        r=(d['traffic']['tick']-k0)/(time.time()-t0)
        held.sort(reverse=True)
        print(f"{len(d['traffic']['agents'])} agents {n:2} sights {what:12} {(d['traffic']['tick']-k0)/fr:.3f} ticks/frame of 4 over {fr} frames, {1000*5/fr:.0f} ms/frame, holds seen {len(held)}, longest ms {held[:4]}")
print('load',os.getloadavg())
p.stdin.close()
