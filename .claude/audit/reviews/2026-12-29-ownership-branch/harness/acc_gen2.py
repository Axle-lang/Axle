import sys
src=open('gen.py',encoding='utf-8').read().split("J=[(n,H")[0]; exec(src)
G='''class Node { pub v : i32; pub next : Node | null; Node(v : i32) { self.v = v; self.next = null; } pub fn after(self) : Node | null { return self.next; } }
class Both { pub a : Card; pub b : Card; pub list : Node | null; Both() { self.a = new Card(1); self.b = new Card(2); self.list = null; }
  pub fn getB(self) : Card { return self.b; }
  pub fn getA(self) : Card { return self.a; }
  pub fn head(self) : Node | null { return self.list; }
  @inline(never) pub fn run(mut self, mut h : Holder, s : Spare) : void { h.kids[0].v = 1; BODY } }
'''
S={'self_direct':'self.a = self.b;','self_call':'self.a = self.getB();','self_same':'self.a = self.getA();','self_same_direct':'self.a = self.a;','self_give':'h.one = self.getB();','self_give_direct':'h.one = self.b;','self_put':'h.put(self.getB());','self_ctor':'let k = new Holder(self.getB()); self.a = new Card(k.one.v);',
'pop_direct':'self.list = new Node(1); let l = self.list; if (l != null) { self.list = l.next; }','pop_call':'self.list = new Node(1); let l = self.list; if (l != null) { self.list = l.after(); }',
'push':'let n = new Node(1); n.next = self.head(); self.list = n;','push_direct':'let n = new Node(1); n.next = self.list; self.list = n;',
'tuple':'let p = (held(s), 1); h.one = p.0;','struct_ret':'let c = s.get(); let d = c; h.one = d;','reb':'var c = held(s); c = new Card(3); h.one = c;','loop':'for (i of 0..2) { h.one = s.get(); }','param_slot':'h.kids[0] = s.get();','read_v':'self.a.v = self.getB().v; self.a = new Card(s.get().v + h.one.v);'}
J=[(n,H+G.replace('BODY',b)+'fn main() : i32 { var h = new Holder(new Card(1)); var b = new Both(); for (i of 0..3) { let s = new Spare(); b.run(mut h, s); } return h.one.v + b.a.v > 0 ? 0 : 1; }\n') for n,b in S.items()]
with P(3) as ex:
  for r in ex.map(lambda a:run(*a),J): print(r)
