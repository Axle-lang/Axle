"""peak.py <axle.exe> : peak memory of each string shape at two round counts, -O2."""
import ctypes, ctypes.wintypes as w, subprocess, sys, os
from concurrent.futures import ThreadPoolExecutor
os.chdir(os.path.dirname(os.path.abspath(__file__)))
class PMC(ctypes.Structure):
    _fields_=[('cb',w.DWORD),('pf',w.DWORD),('peak',ctypes.c_size_t)]+[(n,ctypes.c_size_t) for n in 'abcdefg']
def peak(exe):
    p=subprocess.Popen([exe],stdout=subprocess.DEVNULL); p.wait()
    c=PMC(); c.cb=ctypes.sizeof(c)
    ctypes.windll.psapi.GetProcessMemoryInfo(w.HANDLE(int(p._handle)),ctypes.byref(c),c.cb)
    return c.peak//(1<<20), p.returncode
BASE=open('../srv/s1287_0.axle').read()+'''
fn boundCtor(i : i32) : i64 { let t : string = made(i); var c : Count = new Count(t); return c.n; }
fn onClass(m : Maker, i : i32) : i64 { let t : string = m.text(i); return t.byteLength; }
fn free(i : i32) : i64 { return size(made(i)); }
fn dynText(source : Source, i : i32) : i64 { return source.text(i).byteLength; }
class Named { pub name : string; Named(name : string) { self.name = name; } }
fn keptByCtor(i : i32) : i64 { let c = new Named(made(i)); return c.name.byteLength; }
fn ternBound(i : i32) : i64 { let t = i < 0 ? made(i) : made(i + 1); return t.byteLength; }
fn matchStat(i : i32) : i64 { return match (i % 2) { 0 => size(made(i)), _ => 1, }; }
'''
BASE=BASE.replace('Maker() {}','Maker() { }')
CALLS={'trait':'throughTrait(m, i)','ctor':'toConstructor(i)','ctorbound':'boundCtor(i)','matcharm':'matchArm(i)','ternarm':'ternaryArm(i)','onclass':'onClass(m, i)','free':'free(i)','traittemp':'dynText(m, i)','named':'keptByCtor(i)','ternbound':'ternBound(i)','matchstat':'matchStat(i)'}
exe=sys.argv[1]
def one(k):
    out=[]
    for n in (100000,400000):
        f='%s_%d'%(k,n)
        open(f+'.axle','w').write(BASE+'fn main() : i32 { let m = new Maker(); var s : i64 = 0; for (i of 0..%d) { s = s + %s; } return s > 0 ? 0 : 1; }\n'%(n,CALLS[k]))
        r=subprocess.run([exe,'build',f+'.axle','-O','2','-o',f+'.exe'],capture_output=True,text=True,encoding='utf-8',errors='replace')
        if r.returncode: return k,'BUILD '+(r.stderr+r.stdout)[:400]
        out.append('%d MB rc=%d'%peak(os.path.abspath(f+'.exe')))
    return k,' | '.join(out)
with ThreadPoolExecutor(5) as ex:
    for k,v in ex.map(one,CALLS): print(k.ljust(10),v)
