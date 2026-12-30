import subprocess,os,re,sys
from concurrent.futures import ThreadPoolExecutor as P
exe=sys.argv[1]; W='./target/'
os.environ['AXLE_LIB_DIR']=W+'debug'
H='''class Card { pub v : i32; Card(v : i32) { self.v = v; } pub fn me(self) : Card { return self; } }
class Spare { pub card : Card; pub kids : Card[]; Spare() { self.card = new Card(9); self.kids = new Card[1]; self.kids[0] = new Card(7); }
  pub fn get(self) : Card { return self.card; }
  pub fn again(self) : Card { return self.get(); }
  pub fn first(self) : Card { return self.kids[0]; }
  pub fn made(self) : Card { return new Card(self.card.v); } 
  pub fn all(self) : Card[] { return self.kids; } }
class Nest { pub s : Spare; Nest() { self.s = new Spare(); } pub fn deep(self) : Card { return self.s.card; } }
class Holder { pub one : Card; pub kids : Card[]; Holder(own c : Card) { self.one = c; self.kids = new Card[1]; self.kids[0] = new Card(3); } pub fn put(mut self, own c : Card) : void { self.one = c; } }
fn held(s : Spare) : Card { return s.card; }
fn pick(s : Spare, c : bool) : Card { return c ? s.card : new Card(5); }
fn early(s : Spare, c : bool) : Card { if (c) { return s.card; } return new Card(5); }
fn either(a : Spare, b : Spare, c : bool) : Card { return c ? a.card : b.card; }
fn viaName(s : Spare) : Card { let c = s.card; return c; }
fn taken(own s : Spare) : Card { return s.card; }
fn eat(own c : Card) : i32 { return c.v; }
'''
C={ # name: (statement on h : mut Holder param, s : Spare param) 
'direct':'h.one = s.card;','call':'h.one = held(s);','method':'h.one = s.get();','again':'h.one = s.again();','me':'h.one = s.card.me();','index':'h.one = s.first();','index_direct':'h.one = s.kids[0];',
'made':'h.one = s.made();','pick':'h.one = pick(s, true);','early':'h.one = early(s, true);','vianame':'h.one = viaName(s);','letcall':'let c = held(s); h.one = c;','letdirect':'let c = s.card; h.one = c;',
'arr_all':'h.kids = s.all();','arr_direct':'h.kids = s.kids;','slot':'h.kids[0] = held(s);','lit':'h.kids = [held(s)];','ctor':'let k = new Holder(held(s)); h.one = new Card(k.one.v);','own_arg':'let n = eat(held(s)); h.one = new Card(n);','own_direct':'let n = eat(own s.card); h.one = new Card(n);','put':'h.put(held(s));','read':'h.one = new Card(held(s).v);','either':'h.one = either(s, s, true);','choice':'h.one = s.card.v > 1 ? held(s) : new Card(1);',
}
L={ # same, on a local s in a loop function
'l_direct':'let s = new Spare(); h.one = s.card;','l_call':'let s = new Spare(); h.one = held(s);','l_refill':'var s = new Spare(); h.one = held(s); s.card = new Card(4);','l_refill_direct':'var s = new Spare(); h.one = s.card; s.card = new Card(4);','l_deep':'let n = new Nest(); h.one = n.deep();','l_deep_direct':'let n = new Nest(); h.one = n.s.card;','l_temp':'h.one = held(new Spare());','l_temp_direct':'h.one = (new Spare()).card;','l_tempm':'h.one = new Spare().get();','l_taken':'let s = new Spare(); h.one = taken(own s);','l_self':'h.one = h.one.me();','l_own':'let s = new Spare(); let n = eat(held(s)); h.one = new Card(n);'}
def run(n,src):
  open(n+'.axle','w',encoding='utf-8',newline='\n').write(src); out=[]
  for o in '02':
    r=subprocess.run([exe,'build',n+'.axle','-O',o,'--alloc-stats','-o',f'{n}{o}.exe'],capture_output=True,text=True,encoding='utf-8',errors='replace')
    if r.returncode:
      t=re.sub(r'\x1b\[[0-9;]*m','',r.stdout+r.stderr); m=re.findall(r'\[(E\d+)\] Error: (.{0,60})',t); return n+' REFUSED '+(str(m[0]) if m else t[-150:])
    x=subprocess.run([f'./{n}{o}.exe'],capture_output=True,text=True,errors='replace'); t=x.stdout+x.stderr
    g=lambda k:(re.search(k+r'=(\d+)',t) or [0,'-'])[1]
    out.append(f"rc={x.returncode} {g('allocs')}/{g('frees')}"+(' DOUBLE' if 'DOUBLE' in t else ''))
  return n.ljust(16)+' | '.join(out)
J=[(n,H+f'@inline(never)\nfn job(mut h : Holder, s : Spare) : void {{ {b} }}\nfn main() : i32 {{ var h = new Holder(new Card(1)); for (i of 0..3) {{ let s = new Spare(); job(mut h, s); }} return h.one.v > 0 ? 0 : 1; }}\n') for n,b in C.items()]
J+=[(n,H+f'@inline(never)\nfn job(mut h : Holder) : void {{ {b} }}\nfn main() : i32 {{ var h = new Holder(new Card(1)); for (i of 0..3) {{ job(mut h); }} return h.one.v > 0 ? 0 : 1; }}\n') for n,b in L.items()]
with P(3) as ex:
  for r in ex.map(lambda a:run(*a),J): print(r)
