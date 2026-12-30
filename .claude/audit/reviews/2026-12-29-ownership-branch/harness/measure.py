"""measure.py <exe>: every distinct probe under target/work, built at -O 0 and -O 2 with --alloc-stats.
Writes target/work/lot7/measure.json: {path: {level: [rc, allocs, frees, double, error]}}"""
import os,re,sys,json,hashlib,subprocess
from concurrent.futures import ThreadPoolExecutor
R='./'; W=R+'target/work/'; exe=sys.argv[1]
os.environ['AXLE_LIB_DIR']=R+'target/debug'
seen={}; 
SKIP={'floors','floors-target','srv','nultest','smpnew'}
for d,ds,fs in os.walk(W):
    ds[:]=sorted(x for x in ds if x not in SKIP)
    for f in sorted(fs):
        if f.endswith('.axle'):
            p=os.path.join(d,f).replace('\\','/'); b=open(p,'rb').read()
            if b'fn main' in b and len(b)<20000: seen.setdefault(hashlib.md5(b.replace(b'\r',b'')).hexdigest(),p)
out=W+'measure/'; os.makedirs(out,exist_ok=True)
def one(a):
    k,p,o=a; e=f'{out}{k}_{o}.exe'
    try:
        r=subprocess.run([exe,'build',p,'-O',str(o),'--alloc-stats','-o',e],capture_output=True,timeout=60)
        t=re.sub(r'\x1b\[[0-9;]*m','',(r.stdout+r.stderr).decode('utf-8','replace'))
        if r.returncode: m=re.search(r'\[(E\d+)\]',t); return p,o,[None,0,0,False,m.group(1) if m else 'internal']
        r=subprocess.run([e],capture_output=True,timeout=20); t=(r.stdout+r.stderr).decode('utf-8','replace')
        g=lambda n:int((re.findall(r'\b'+n+r'=(\d+)',t) or [-1])[-1])
        return p,o,[r.returncode,g('allocs'),g('frees'),'DOUBLE FREE' in t,'']
    except subprocess.TimeoutExpired: return p,o,[None,0,0,False,'timeout']
    finally:
        if os.path.exists(e): os.remove(e)
jobs=[(k,p,o) for k,p in seen.items() for o in (0,2)]
print(len(seen),'programs',flush=True); res={}
with ThreadPoolExecutor(3) as ex:
    for p,o,v in ex.map(one,jobs): res.setdefault(p[len(W):],{})[o]=v
json.dump(res,open(W+'lot7/measure.json','w'),indent=0)
print('done')
