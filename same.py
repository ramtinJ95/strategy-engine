"""The same sight answers on the same ticks at 1x, 4x and a window's pace. Each answer goes into an order."""
import json,subprocess,sys,os
SRC="""--!strict
return {
  version = 1,
  every = 300,
  tick = function(event, ask, order)
    if event.tick % 900 ~= 0 or event.tick > 4500 then return end
    local n = 1 + #ask.sight('watch')
    for _, one in ask.people() do
      if one.id == 'plot12.1' or one.id == 'plot4.1' or one.id == 'plot8.1' then n += 10 * #ask.sight(one.id) end
    end
    local look = ask.sight('plot12.2', 112, 0)
    if look.look == 'seen' then n += 100 end
    order.reorder(0, n + look.metres // 1 * 1000)
  end,
}
"""
def run(rate,pace):
    p=subprocess.Popen([sys.argv[1],'--drive'],stdin=subprocess.PIPE,stdout=subprocess.PIPE,stderr=subprocess.DEVNULL,text=True,env=dict(os.environ,**({} if pace else {'STRATEGY_DRIVE_HZ':'10'})))
    def s(**k):
        p.stdin.write(json.dumps(k)+'\n'); p.stdin.flush(); d=json.loads(p.stdout.readline())
        sc=d.get('script') or {}
        for bad in (d.get('editor_error'),sc.get('failed'),sc.get('order_refused')):
            if bad: print('ERR',bad)
        return d
    c=lambda control,**k: s(op='control',control=control,**k)
    s(op='settle'); c('speed',rate=0)
    for at in ([112,0],[115,3],[118,4],[128,-33]): c('put_person',kind='stranger',at=at); s(op='settle')
    c('duty',carrier='plot12.2',on=False); s(op='settle'); c('send',carrier='plot12.2',to={'ground':[108,-34]}); s(op='settle')
    c('apply_script',script=dict(source=SRC)); s(op='settle')
    if pace: s(op='window_pace',on=True)
    c('speed',rate=rate)
    while True:
        d=s(op='advance',frames=5)
        if d['traffic']['tick']>4600: break
    p.stdin.close(); p.wait()
    return [(o['tick'],o['order'].get('units')) for o in d['script']['orders']]
a=[run(*x) for x in ((1,False),(4,False),(4,True))]
for x in a: print(x)
print('same',a[0]==a[1]==a[2])
