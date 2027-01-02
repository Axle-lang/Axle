//! What a call hands back of a borrowed object, given away and kept as a look.

use crate::tests::{accepts, analyze_code, raised_codes};

/// `s` is borrowed and `h` is the new owner in every fixture.
const TYPES: &str = "class Card { pub v : i32; pub next : Card | null;
    Card(v : i32) { self.v = v; self.next = null; }
    pub fn me(self) : Card { return self; } }
class Spare {
    pub card : Card; pub cards : Card[];
    Spare() { self.card = new Card(1); self.cards = [new Card(2)]; }
    pub fn get(self) : Card { return self.card; }
    pub fn again(self) : Card { return self.get(); }
    pub fn all(self) : Card[] { return self.cards; }
    pub fn first(self) : Card { return self.cards[0]; }
    pub fn twin(self) : Shared<Spare> { return share new Spare(); }
    pub fn made(self) : Card { return new Card(self.card.v); } }
class Holder {
    pub one : Card; pub cards : Card[];
    Holder(own c : Card) { self.one = c; self.cards = new Card[1]; }
    pub fn put(mut self, own c : Card) : void { self.one = c; } }
struct Pair { pub card : Card; pub n : i32; }
class Boxed { pub pair : Pair; Boxed() { self.pair = Pair { card: new Card(1), n: 1 }; } }
fn held(s : Spare) : Card { return s.card; }
fn pick(s : Spare, c : bool) : Card { return c ? s.card : new Card(5); }
fn eat(own c : Card) : i32 { return c.v; }
fn copied(c : Card) : Card { return new Card(c.v); }
fn at(a : Card[]) : Card { return a[0]; }
";

const E0513: &str = "E0513";

/// A function that runs `body` with a borrowed `s` and a `mut` holder `h`.
fn job(body: &str) -> String {
    format!("{TYPES}fn job(mut h : Holder, s : Spare, c : bool) : void {{ {body} }}")
}

/// A function that runs `body` with a borrowed handle `s`, one of its own `o`, and a
/// `rack` of handles.
fn shared_job(body: &str) -> String {
    let rack = "class Rack { pub spare : Shared<Spare>; pub all : Shared<Spare>[];
    Rack() { self.spare = share new Spare(); self.all = [self.spare]; } }
fn look(c : Card) : i32 { return c.v; }";
    format!(
        "{TYPES}{rack}
fn job(mut h : Holder, s : Shared<Spare>, own o : Shared<Spare>, rack : Rack, c : bool) : void {{
    h.one.v = 0;
    {body}
}}"
    )
}

/// A method of a class that owns two cards, running `body`.
fn method(body: &str) -> String {
    format!(
        "{TYPES}class Both {{ pub a : Card; pub b : Card;
    Both() {{ self.a = new Card(1); self.b = new Card(2); }}
    pub fn second(self) : Card {{ return self.b; }}
    pub fn run(mut self, mut h : Holder) : void {{ {body} }} }}"
    )
}

#[test]
fn test_lent_result_stored_in_a_longer_lived_place_is_refused() {
    let refused = [
        "h.one = held(s);",
        "h.one = s.get();",
        "h.one = s.again();",
        "h.one = s.card.me();",
        "h.one = s.get().me();",
        "h.one = pick(s, c);",
        "h.cards = s.all();",
        "h.cards = [held(s)];",
        "h.cards[0] = held(s);",
        "h.one = c ? held(s) : new Card(3);",
        "h.one = c ? new Card(3) : held(s);",
        "for (i of 0..2) { h.one = s.get(); }",
        "h.one.next = held(s).next;",
    ];
    for body in refused {
        assert_eq!(raised_codes(&job(body)), [E0513], "{body}");
    }
}

#[test]
fn test_lent_result_given_to_a_callee_or_a_constructor_is_refused() {
    let refused = [
        "h.one.v = eat(held(s));",
        "h.put(held(s));",
        "let k = new Holder(held(s)); h.one.v = k.one.v;",
        "h.put(c ? s.get() : new Card(1));",
    ];
    for body in refused {
        assert_eq!(raised_codes(&job(body)), [E0513], "{body}");
    }
}

/// A slot a function read out is refused to whoever may release it at once.
#[test]
fn test_lent_result_of_a_slot_given_to_a_callee_is_refused() {
    let refused = [
        "h.one.v = eat(s.first());",
        "h.put(s.first());",
        "let k = new Holder(s.first()); h.one.v = k.one.v;",
        "h.one.v = eat(c ? s.first() : new Card(1));",
        "h.one.v = eat(s.first().me());",
        "h.one.v = eat(s.cards[0].me());",
        "h.one.v = eat(at(s.cards));",
        "h.one.v = eat(at(s.all()));",
        "for (k of s.cards) { h.one.v = eat(k.me()); }",
        "let a = [s.first()]; h.one.v = eat(own a[0]);",
        "let a : Card[] = [held(s)]; h.one.v = eat(at(a));",
        "let a : Card[] = [held(s)]; h.one = at(a);",
    ];
    let is_missed = |body: &&str| raised_codes(&job(body)) != [E0513];
    let missed: Vec<_> = refused.into_iter().filter(is_missed).collect();
    assert_eq!(missed, [""; 0]);
}

/// The slot keeps its object: a store leaves the release to no one, and a look takes none.
#[test]
fn test_lent_result_of_a_slot_is_accepted_where_the_slot_itself_is() {
    let accepted = [
        "h.one = s.first();",
        "let k = s.first(); h.one = k;",
        "h.cards[0] = s.first();",
        "let a = [s.first()]; h.one = a[0];",
        "h.one = at(s.cards);",
        "h.one.v = s.first().v;",
        "h.one = copied(s.first());",
        "h.one.v = eat(copied(s.first()));",
        "let t = new Spare(); h.one.v = eat(t.first());",
        "let a : Card[] = [new Card(4)]; h.one.v = eat(at(a));",
    ];
    for body in accepted {
        assert_eq!(raised_codes(&job(body)), [""; 0], "{body}");
    }
}

#[test]
fn test_lent_result_given_through_a_name_is_refused() {
    let refused = [
        "let k = held(s); h.one = k;",
        "let k = held(s); let l = k; h.one = l;",
        "let t = s; h.one = held(t);",
        "var k = new Card(1); if (c) { k = held(s); } h.one = k;",
        "var k = new Card(1); for (i of 0..3) { h.one = k; k = held(s); }",
        "let a = new Card[1]; a[0] = held(s); h.cards = a;",
        "let a = new Card[2]; a[0] = new Card(1); a[1] = held(s); let b = a; h.cards = b;",
        "let d = h.cards; d[0] = held(s);",
    ];
    for body in refused {
        assert!(raised_codes(&job(body)).contains(&E0513), "{body}");
    }
}

/// A slot of a local array hands on what it was given, read directly or not.
#[test]
fn test_lent_result_given_away_from_a_slot_is_refused() {
    let refused = [
        "let a = [held(s)]; h.one = a[0];",
        "let a = [s.card]; h.one = a[0];",
        "let a = [new Card(1), s.card]; let k = a[1]; h.one = k;",
        "let a = [held(s)]; h.one.v = eat(own a[0]);",
        "for (k of [held(s)]) { h.one = k; }",
        "for (k of [s.card, new Card(2)]) { h.put(own k); }",
        "let a = new Card[1]; a[0] = held(s); h.one = c ? a[0] : new Card(3);",
        "let g = [[new Card(1)], [held(s)]]; h.one = g[1][0];",
        "let g = [[s.card]]; let row = g[0]; h.one = row[0];",
        "let a = c ? [held(s)] : [new Card(1)]; h.one = a[0];",
        "let g = new Card[][1]; g[0] = [held(s)]; h.cards = g[0];",
        "var g = [[new Card(1)], [new Card(2)]]; g[1][0] = held(s); let row = g[1]; h.one = row[0];",
        "let g = new Card[][1]; g[0] = [held(s)]; h.one = g[0][0];",
        "let g = new Card[][1]; g[0] = new Card[1]; let row = g[0]; row[0] = held(s); h.cards = g[0];",
        "var k = new Card(1); let a = [s.card]; k = a[0]; h.put(own k);",
        "let a = new Card[1]; let b = a; b[0] = held(s); h.cards = a;",
        "let a = new Card[1]; let b = a; a[0] = held(s); h.cards = b;",
        "let a = s.all(); a[0] = held(s); h.one.v = 1;",
    ];
    let is_missed = |body: &&str| !raised_codes(&job(body)).contains(&E0513);
    let missed: Vec<_> = refused.into_iter().filter(is_missed).collect();
    assert_eq!(missed, [""; 0]);
}

#[test]
fn test_lent_result_accepts_a_look_into_a_slot() {
    let accepted = [
        "let a = [held(s)]; h.one.v = a[0].v;",
        "let a = [s.card]; h.one = copied(a[0]);",
        "for (k of [held(s), s.card]) { h.one.v = k.v; }",
        "let a = [new Card(1)]; h.one.v = a[0].v;",
        "let g = [[held(s)], [s.card]]; h.one.v = g[0][0].v + g[1][0].v;",
        "let d = h.cards; d[0] = new Card(4);",
    ];
    for body in accepted {
        assert_eq!(raised_codes(&job(body)), [""; 0], "{body}");
    }
}

#[test]
fn test_lent_result_of_the_receiver_is_refused() {
    let refused = [
        "self.a = self.second(); h.one.v = 1;",
        "h.one = self.second();",
        "h.put(self.second());",
        "let k = new Holder(self.second()); h.one.v = k.one.v;",
        "let k = self.second(); h.one = k;",
    ];
    for body in refused {
        assert_eq!(raised_codes(&method(body)), [E0513], "{body}");
    }
}

#[test]
fn test_lent_result_given_to_the_base_constructor_is_refused() {
    let source =
        format!("{TYPES}class Kept extends Holder {{ Kept(s : Spare) {{ super(held(s)); }} }}");
    assert_eq!(raised_codes(&source), [E0513]);
}

/// What a store replaces keeps one owner when the new value comes out of it. The first
/// element of a list is taken off that way.
#[test]
fn test_lent_result_put_back_where_it_was_read_is_accepted() {
    let list = format!(
        "{TYPES}class List {{ pub head : Card | null; pub spare : Card | null;
    List() {{ self.head = null; self.spare = null; }}
    pub fn first(self) : Card | null {{ return self.head; }}
    pub fn run(mut self) : void {{ BODY }} }}
fn after(c : Card) : Card | null {{ return c.next; }}"
    );
    let accepted = [
        "let l = self.head; if (l != null) { self.head = after(l); }",
        "let l = self.head; if (l != null) { let n = after(l); self.head = n; }",
        "let l = self.head; if (l != null) { self.head = l.me(); }",
    ];
    for body in accepted {
        let source = list.replace("BODY", body);
        assert_eq!(raised_codes(&source), [""; 0], "{body}");
    }
    let refused = [
        "let l = self.head; if (l != null) { self.spare = after(l); }",
        "let l = self.spare; if (l != null) { self.head = after(l); }",
        "self.spare = self.first();",
        // One arm puts the value back, the other gives a second place what `spare` holds.
        "let l = self.head; let m = self.spare; if (l != null && m != null) { self.head = m.v > 1 ? after(l) : after(m); }",
    ];
    for body in refused {
        let source = list.replace("BODY", body);
        assert_eq!(raised_codes(&source), [E0513], "{body}");
    }
    assert_eq!(raised_codes(&job("h.one = h.one.me();")), [""; 0]);
    let walked_down = "var n = self.head; while (n != null) { self.spare = after(n); n = n.next; }";
    assert!(raised_codes(&list.replace("BODY", walked_down)).contains(&E0513));
}

/// The caller owns what a function made, and a look gives nothing away.
#[test]
fn test_lent_result_accepts_a_new_object_and_a_look() {
    let accepted = [
        "h.one = s.made();",
        "h.one = copied(held(s));",
        "h.one = new Card(held(s).v);",
        "h.one.v = held(s).v;",
        "let k = held(s); h.one.v = k.v;",
        "h.one = s.first();",
        "var k = held(s); k = new Card(3); h.one = k;",
        "h.one.v = held(s).v + s.get().v;",
        "var g = [[new Card(1)], [new Card(2)]]; g[1][0] = held(s); h.one.v = g[1][0].v;",
    ];
    for body in accepted {
        assert_eq!(raised_codes(&job(body)), [""; 0], "{body}");
    }
}

#[test]
fn test_lent_result_accepts_handing_it_back_to_the_caller() {
    let accepted = [
        "fn f(s : Spare) : Card { return held(s); }",
        "fn f(s : Spare) : Card { let k = s.get(); return k; }",
        "fn f(own s : Spare) : i32 { let k = held(s); return k.v; }",
        "fn f(s : Spare) : Card[] { return [held(s), held(s)]; }",
        "fn f(s : Spare) : Card[] { let a = new Card[1]; a[0] = held(s); return a; }",
    ];
    for source in accepted {
        assert!(accepts(&format!("{TYPES}{source}")), "{source}");
    }
}

/// The object of a `Shared<T>` belongs to its handles, wherever the handle comes from.
#[test]
fn test_lent_result_out_of_a_shared_object_is_refused() {
    let handles = [
        ("", "s", "s"),
        ("let t = s;", "t", "s"),
        ("let t = share new Spare();", "t", "t"),
        ("let t = c ? s : share new Spare();", "t", "s"),
        ("", "s.twin().twin()", "Shared<T>"),
        ("", "rack.spare", "rack"),
        ("let r = new Rack();", "r.spare", "Shared<T>"),
        ("", "rack.all[0]", "rack"),
        ("", "o", "o"),
    ];
    let gifts = [
        "h.one = HANDLE.get();",
        "h.one = HANDLE.again();",
        "h.one = HANDLE.get().me();",
        "h.one = HANDLE.card.me();",
        "h.one = c ? new Card(1) : HANDLE.get();",
        "let k = HANDLE.get(); h.one = k;",
        "let a = [HANDLE.get()]; h.one = a[0];",
        "h.put(HANDLE.get());",
        "eat(HANDLE.get());",
        "eat(HANDLE.first());",
        "let n = new Holder(HANDLE.get()); h.one.v = n.one.v;",
    ];
    for (declared, handle, owner) in handles {
        for gift in gifts {
            let body = format!("{declared} {}", gift.replace("HANDLE", handle));
            let told = format!("this value still belongs to `{owner}`");
            let errors = analyze_code(&shared_job(&body)).expect_err("a second owner");
            let [refusal] = errors.as_slice() else {
                panic!("{body}: {errors:?}");
            };
            assert_eq!(refusal.code.stable_id(), E0513, "{body}");
            assert!(refusal.message.starts_with(&told), "{body}: {refusal:?}");
        }
    }
}

/// A look, a new object, a handle and a result handed back keep one owner.
#[test]
fn test_lent_result_accepts_a_look_into_a_shared_object() {
    let accepted = [
        "h.one.v = s.get().v;",
        "h.one.v = look(s.get());",
        "let k = s.get(); h.one.v = k.v + look(k);",
        "h.one = s.made();",
        "h.one = copied(s.get());",
        "h.one = new Card(s.get().v);",
        "var k = s.get(); k = new Card(3); h.one = k;",
        "var r = new Rack(); r.spare = s;",
        "var r = new Rack(); r.spare = s.twin();",
        "let a = [s.get(), s.card]; h.one.v = a[1].v;",
    ];
    for body in accepted {
        assert_eq!(raised_codes(&shared_job(body)), [""; 0], "{body}");
    }
    let handed_back = "fn f(s : Shared<Spare>) : Card { return s.get(); }";
    assert!(accepts(&format!("{TYPES}{handed_back}")));
}

/// The list of a shared object takes its first element off like any other.
#[test]
fn test_lent_result_put_back_in_a_shared_object_is_accepted() {
    let list = "class List { pub head : Card | null; List() { self.head = null; } }
fn after(c : Card) : Card | null { return c.next; }
fn f(mut s : Shared<List>) : void { let l = s.head; if (l != null) { s.head = after(l); } }
fn g() : void { let s = share new List(); let l = s.head; if (l != null) { s.head = after(l); } }";
    assert_eq!(raised_codes(&format!("{TYPES}{list}")), [""; 0]);
}

/// A counted handle is shared by whoever receives it.
#[test]
fn test_lent_result_accepts_a_shared_handle() {
    let source = "class Card { pub v : i32; Card() { self.v = 1; } }
class Spare { pub card : Shared<Card>; Spare() { self.card = share new Card(); }
    pub fn get(self) : Shared<Card> { return self.card; } }
fn job(mut h : Spare, s : Spare) : void { h.card = s.get(); }";
    assert!(accepts(source));
}

/// A literal hands back what each of its members was given, and a number read out of a
/// lent object is no part of it.
#[test]
fn test_lent_result_is_followed_member_by_member() {
    let refused = [
        "let p = Pair { card: held(s), n: 1 }; h.one = p.card;",
        "let p = (held(s), new Card(1)); h.one = p.0;",
    ];
    for body in refused {
        assert!(raised_codes(&job(body)).contains(&E0513), "{body}");
    }
    let accepted = [
        "let p = (held(s), new Card(1)); h.one.v = p.1.v;",
        "let a : i32[] = [held(s).v, 2]; h.one.v = a[0];",
    ];
    for body in accepted {
        assert_eq!(raised_codes(&job(body)), [""; 0], "{body}");
    }
    let numbers = format!(
        "{TYPES}class Nums {{ pub all : i32[]; Nums() {{ self.all = [1]; }} }}
fn job(mut h : Nums, s : Spare) : void {{ h.all = [held(s).v, 2]; }}"
    );
    assert_eq!(raised_codes(&numbers), [""; 0]);
}
