import re,sys
def fns(p):
    out={};cur=None
    for l in open(p,encoding='utf8',errors='replace'):
        m=re.match(r'define .*?@("[^"]+"|[\w.$]+)\(',l)
        if m: cur=m[1]; out[cur]=0
        elif l.startswith('}'): cur=None
        elif cur and l.startswith('  '): out[cur]+=1
    return out
a,b=map(fns,sys.argv[1:3]); print(sum(a.values()),sum(b.values()))
for k in sorted(set(a)|set(b)):
    if a.get(k)!=b.get(k): print('  ',k,a.get(k),b.get(k))
