import json,subprocess,sys
p=subprocess.Popen([sys.argv[1],'--drive'],stdin=subprocess.PIPE,stdout=subprocess.PIPE,stderr=subprocess.DEVNULL,text=True)
def s(**k):
    p.stdin.write(json.dumps(k)+'\n'); p.stdin.flush(); d=json.loads(p.stdout.readline())
    x=d.get('script') or {}
    for b in (d.get('editor_error'),x.get('failed'),x.get('order_refused')):
        if b: print('ERR',b)
    return d
c=lambda control,**k: s(op='control',control=control,**k)
s(op='settle'); c('speed',rate=0)
for w in ('plot4.1','plot12.2'):
    c('duty',carrier=w,on=False); s(op='settle'); c('send',carrier=w,to=dict(site=w.split('.')[0])); s(op='settle')
c('speed',rate=4)
for w in ('plot4.1','plot12.2'): s(op='wait_for',until=dict(state='standing',agent=w),max_frames=1500)
c('speed',rate=0)
for at in ([138,-28],[126,36]): c('put_person',kind='stranger',at=at); s(op='settle')
SRC="""--!strict
return { version = 1, sighting = function(event, ask, order)
  order.reorder(0, #event.people * 100 + #ask.sightings())
end }"""
c('apply_script',script=dict(source=SRC)); s(op='settle'); c('speed',rate=1)
d=s(op='advance',frames=200)
for o in d['script'].get('orders',[]):
    r=o['by']['on']['sighting']; print(o['tick'],o['order']['units'],'by',r['by'],r['site'],[(x['who'],x['by']) for x in r['people']])
print([l[0] for l in d['labels'] if 'tells' in l[0]])
