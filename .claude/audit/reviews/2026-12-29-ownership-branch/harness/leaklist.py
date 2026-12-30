import re,os,collections
W='./target/work/lot7/'
out=collections.OrderedDict(); odd=[]
for d in open(W+'folders.txt').read().split():
    p=W+d+'/bt.txt'
    if not os.path.exists(p): odd.append((d,'no bt.txt')); continue
    for l in open(p,encoding='utf-8',errors='replace'):
        m=re.match(r'(\S+?)_([0-3])\s+(.*)',l)
        if not m: odd.append((d,l.strip()[:90])); continue
        n,o,rest=m.groups()
        a=[int(x) for x in re.findall(r'allocs=(\d+)',rest)]; f=[int(x) for x in re.findall(r'frees=(\d+)',rest)]
        rc=re.search(r'rc=(-?\d+)',rest)
        if 'BUILD' in rest: continue
        if not a or not f: odd.append((d,l.strip()[:110])); continue
        if a[-1]!=f[-1]: out.setdefault((d,n),{})[o]=(a[-1],f[-1],rc and rc.group(1))
miss=[k for k in out if not os.path.exists(W+k[0]+'/'+k[1]+'.axle')]
if __name__=='__main__':
    print(len(out),'leaking; missing source',miss[:8],len(miss)); print(len(odd)); 
    for o in odd[:25]: print(o)
    per=collections.Counter(k[0] for k in out); print(per)
    print([ (k,v) for k,v in out.items() if any(x[1]>x[0] for x in v.values())])
