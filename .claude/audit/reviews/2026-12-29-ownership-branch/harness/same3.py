"""same3.py <a.exe> <b.exe> <repo>: which samples and benches the two compilers lower differently (hir, llvm-raw)."""
import sys,os,re,subprocess,tempfile,pathlib,concurrent.futures as cf
a,b,repo=sys.argv[1:4]; repo=pathlib.Path(repo)
files=[p for d in('tests/samples/compile_pass','tests/bench') for p in sorted((repo/d).rglob('*.axle'))]
tmp=tempfile.mkdtemp(dir=os.path.dirname(os.path.abspath(__file__)))
def text(exe,f,kind,tag):
    out=os.path.join(tmp,f'{abs(hash((str(f),kind)))}.{tag}')
    r=subprocess.run([exe,'build',str(f),'-O','0','--emit='+kind,'-o',out],capture_output=True,timeout=120)
    if not os.path.exists(out): return 'ERR '+re.sub(rb'\x1b\[[0-9;]*m',b'',r.stderr).decode('utf8','replace')[:300]
    t=open(out,encoding='utf8',errors='replace').read(); os.remove(out); return re.sub(r'(?m)^(source_filename|; ModuleID).*$','',t)
def job(x):
    f,k=x; ta,tb=text(a,f,k,'a'),text(b,f,k,'b')
    return None if ta==tb else (k,str(f.relative_to(repo)),ta.count('\n'),tb.count('\n'))
with cf.ThreadPoolExecutor(6) as ex: res=list(ex.map(job,[(f,k) for f in files for k in('hir','llvm-raw')]))
diff=[r for r in res if r]; print(len(res),'cases,',len(diff),'differ')
for r in sorted(diff): print(*r)
