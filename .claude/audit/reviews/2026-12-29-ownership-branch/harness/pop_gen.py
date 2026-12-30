import subprocess,re,sys,os
exe=sys.argv[1]; W='./target/work/lot7/pop/'
H='''class Node { pub v : i32; pub next : Node | null; Node(v : i32) { self.v = v; self.next = null; } }
class List { pub head : Node | null; List() { let a = new Node(1); let b = new Node(2); b.next = new Node(3); a.next = b; self.head = a; }
  @inline(never) pub fn sum(self) : i32 { var s = 0; var n = self.head; while (n != null) { s += n.v; n = n.next; } return s; }
  %s }
@inline(never) fn run(mut l : List) : void { %s }
fn main() : i32 { var l = new List(); run(mut l); let k = [new Node(100), new Node(200), new Node(300)]; println(l.sum()); return k.length > 5 ? 1 : 0; }
'''
C={
'let_self':('@inline(never) pub fn pop(mut self) : void { let l = self.head; if (l != null) { self.head = l.next; } }','l.pop();'),
'let_par':('','let h = l.head; if (h != null) { l.head = h.next; }'),
'direct_self':('@inline(never) pub fn pop(mut self) : void { let h = self.head; if (h != null) { let n = h.next; self.head = n; } }','l.pop();'),
'val_self':('@inline(never) pub fn pop(mut self) : i32 { let h = self.head; if (h == null) { return 0; } let v = h.v; self.head = h.next; return v; }','let v = l.pop();'),
'safe_self':('@inline(never) pub fn pop(mut self) : void { self.head = self.head?.next; }','l.pop();'),
'twice':('@inline(never) pub fn pop(mut self) : void { let l = self.head; if (l != null) { self.head = l.next; } }','l.pop(); l.pop();'),
}
for n,(m,b) in C.items():
  open(W+n+'.axle','w').write(H%(m,b)); o=[]
  for O in '02':
    r=subprocess.run([exe,'build',W+n+'.axle','-O',O,'--alloc-stats','-o',W+n+O+'.exe'],capture_output=True,text=True,encoding='utf-8',errors='replace')
    if r.returncode:
      t=re.sub(r'\x1b\[[0-9;]*m','',r.stdout+r.stderr); o.append('REFUSED '+str(re.findall(r'\[(E\d+)\] Error: (.{0,80})',t)[:1])); break
    x=subprocess.run([W+n+O+'.exe'],capture_output=True,text=True,errors='replace'); t=x.stdout+x.stderr
    g=lambda k:(re.search(k+r'=(\d+)',t) or [0,'-'])[1]
    o.append(f"rc={x.returncode} out={x.stdout.split()[:1]} {g('allocs')}/{g('frees')}"+(' DOUBLE' if 'DOUBLE' in t else ''))
  print(n.ljust(12),' | '.join(o))
