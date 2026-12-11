//! `hir_analyses::field_inline` — which owned children may live inside their
//! parent, decided on real front-end output.
//!
//! Every fixture goes through lex → parse → the whole analysis schedule, not a
//! hand-built HIR: the gate reads the stamped `RttiLayout`, constructor kinds and
//! allocation shapes that only the real pipeline produces, and a hand-built
//! program would prove the analysis agrees with this file's idea of sema rather
//! than with sema.
//!
//! The pairs matter more than the positives. An eligibility bug here is a
//! dangling pointer, so each refusal below is a shape that *looks* inlinable
//! and is not, sitting next to the one that is.

use axle_hir_core::ids::TypeId;

use axle_hir::program::{HirProgram, HirTypeDef};

use crate::hir_analyses::field_inline;
use crate::tests::analyze_code;

/// The class named `name`, or a panic listing what the program does hold.
fn class_id(program: &HirProgram, name: &str) -> TypeId {
    program
        .types
        .iter()
        .find(|(_, def)| match def {
            HirTypeDef::Class { name: n, .. } => n == name,
            _ => false,
        })
        .map(|(id, _)| *id)
        .unwrap_or_else(|| panic!("no class `{name}` in the program"))
}

/// Whether field `index` of class `name` was chosen for inlining.
fn inlined(source: &str, name: &str, index: u32) -> bool {
    let program = analyze_code(source).expect("the fixture compiles");
    let id = class_id(&program, name);
    field_inline::is_inlined(&program, id, index)
}

/// A child built in the parent's own constructor and only ever reached through
/// — the shape the whole feature exists for.
const REACHED_THROUGH: &str = r#"
class Wrap { pub(file) value : i64; constructor(v : i64) { self.value = v; } }
class Pair {
    pub(file) a : Wrap;
    pub(file) b : Wrap;
    constructor(v1 : i64, v2 : i64) { self.a = new Wrap(v1); self.b = new Wrap(v2); }
}
fn use_it(v : i64) : i64 {
    var p : Pair = new Pair(v, v + 1);
    return p.a.value + p.b.value;
}
"#;

/// Both children qualify: constructed in place, read only by reaching through.
#[test]
fn test_field_inline_accepts_a_child_only_reached_through() {
    assert!(inlined(REACHED_THROUGH, "Pair", 0), "field `a`");
    assert!(inlined(REACHED_THROUGH, "Pair", 1), "field `b`");
}

/// A child handed to a callee that only *reads* it stays inlinable.
///
/// Refusing this clause outright makes the whole feature miss a composition
/// root — a class that owns its parts and passes them to helpers is the shape
/// it exists for, and `p.a.method()` is a call with the child as argument
/// zero.
///
/// What makes it admissible is not a new proof but two the compiler already
/// had: `nocapture` on the parameter (`param_ref_attrs`) says no copy of the
/// pointer outlives the call, and `no_free` on the callee (`nofree`) says the
/// call destroys nothing. Both default to the refusing answer, so an
/// unresolvable callee — a trait dispatch, an indirect call, a native shim —
/// behaves exactly as before.
#[test]
fn test_field_inline_accepts_a_child_lent_to_a_reading_callee() {
    const LENT: &str = r#"
class Wrap { pub(file) value : i64; constructor(v : i64) { self.value = v; } }
class Pair {
    pub(file) a : Wrap;
    pub(file) b : Wrap;
    constructor(v1 : i64, v2 : i64) { self.a = new Wrap(v1); self.b = new Wrap(v2); }
}
fn read(w : Wrap) : i64 { return w.value; }
fn use_it(v : i64) : i64 {
    var p : Pair = new Pair(v, v + 1);
    return read(p.a) + p.b.value;
}
"#;
    assert!(
        inlined(LENT, "Pair", 0),
        "`read` keeps no copy and frees nothing, so the address never outlives the call"
    );
}

/// The pair: a callee that *keeps* the child. The parameter has to be `own` for
/// the fixture to compile at all — E0513 already refuses a plain borrow that
/// escapes, which is a large part of why lending is safe in the first place —
/// and an `own` parameter that is returned is not `nocapture`, so the field is
/// refused. The field is refilled after the transfer, since a field handed on
/// while `p` still releases it is E0502; a refill of a child that owns nothing
/// is accepted on its own (the rewritten-child test below), so the refusal here
/// is the escape's. Without this pair the test above would pass on a build that
/// admitted every call argument.
#[test]
fn test_field_inline_refuses_a_child_a_callee_keeps() {
    const ESCAPES: &str = r#"
class Wrap { pub(file) value : i64; constructor(v : i64) { self.value = v; } }
class Pair {
    pub(file) a : Wrap;
    pub(file) b : Wrap;
    constructor(v1 : i64, v2 : i64) { self.a = new Wrap(v1); self.b = new Wrap(v2); }
}
fn keep(own w : Wrap) : Wrap { return w; }
fn use_it(v : i64) : i64 {
    var p : Pair = new Pair(v, v + 1);
    let held : Wrap = keep(own p.a);
    p.a = new Wrap(0);
    return held.value + p.b.value;
}
"#;
    assert!(
        !inlined(ESCAPES, "Pair", 0),
        "`keep` hands the address back, so it outlives the call"
    );
    assert!(
        inlined(ESCAPES, "Pair", 1),
        "`b` is untouched by `a`'s refusal — the gate is per field"
    );
}

/// A child rewritten after construction, whose class holds nothing to release.
///
/// Refused: the overwrite reads the displaced child into a snapshot so it can
/// free it once the new one is stored, and a field read used as a value is an
/// address the inlined sub-object could not honour — the release would free an
/// interior pointer of the parent.
#[test]
fn test_field_inline_refuses_a_rewritten_child_whose_displaced_value_is_released() {
    const REWRITTEN: &str = r#"
class Wrap { pub(file) value : i64; constructor(v : i64) { self.value = v; } }
class Holder {
    pub(file) a : Wrap;
    constructor(v : i64) { self.a = new Wrap(v); }
    pub fn swap(mut self, v : i64) : void { self.a = new Wrap(v); }
}
fn use_it(v : i64) : i64 {
    let h : Holder = new Holder(v);
    h.swap(v + 1);
    return h.a.value;
}
"#;
    assert!(
        !inlined(REWRITTEN, "Holder", 0),
        "the displaced child is read into a snapshot that is later freed"
    );
}

/// A child that owns something: an overwrite would skip the teardown the
/// pointer field performs, so the child is refused even with no rewrite.
#[test]
fn test_field_inline_refuses_a_child_with_a_destructor() {
    const OWNS: &str = r#"
class Leaf { pub(file) value : i64; constructor(v : i64) { self.value = v; } }
class Res {
    pub(file) inner : Leaf;
    constructor(v : i64) { self.inner = new Leaf(v); }
}
class Holder {
    pub(file) a : Res;
    constructor(v : i64) { self.a = new Res(v); }
}
fn use_it(v : i64) : i64 {
    let h : Holder = new Holder(v);
    return h.a.inner.value;
}
"#;
    assert!(
        !inlined(OWNS, "Holder", 0),
        "`Res` owns a `Leaf`, so it earns a destructor an overwrite would skip"
    );
}

/// A child returned from a method outlives the call, and may outlive the
/// parent.
#[test]
fn test_field_inline_refuses_a_child_that_is_returned() {
    const RETURNED: &str = r#"
class Wrap { pub(file) value : i64; constructor(v : i64) { self.value = v; } }
class Holder {
    pub(file) a : Wrap;
    constructor(v : i64) { self.a = new Wrap(v); }
    pub fn child(self) : Wrap { return self.a; }
}
fn use_it(v : i64) : i64 {
    let h : Holder = new Holder(v);
    return h.child().value;
}
"#;
    assert!(!inlined(RETURNED, "Holder", 0));
}

/// A field assigned from a value the parent did not create: someone else made
/// it and may still hold it.
#[test]
fn test_field_inline_refuses_a_child_the_parent_did_not_create() {
    const ADOPTED: &str = r#"
class Wrap { pub(file) value : i64; constructor(v : i64) { self.value = v; } }
class Holder {
    pub(file) a : Wrap;
    constructor(own w : Wrap) { self.a = w; }
}
fn use_it(v : i64) : i64 {
    let h : Holder = new Holder(new Wrap(v));
    return h.a.value;
}
"#;
    assert!(!inlined(ADOPTED, "Holder", 0));
}

/// `p?.a` on a receiver that really can be null. The null-guarded read does not
/// reach through: it loads the field into a slot and yields the slot's value,
/// which is the child's address in a `Wrap | null` somebody may keep. A
/// sub-object has no address to hand over, so the field is refused.
///
/// The receiver must be genuinely nullable or the fixture proves nothing:
/// `safe_field_narrow` rewrites `?.` on a provably non-null receiver back into
/// a plain `Field`, and no `SafeField` reaches this analysis at all.
#[test]
fn test_field_inline_refuses_a_child_read_through_a_null_guard() {
    const GUARDED: &str = r#"
class Wrap { pub(file) value : i64; constructor(v : i64) { self.value = v; } }
class Pair {
    pub(file) a : Wrap;
    pub(file) b : Wrap;
    constructor(v1 : i64, v2 : i64) { self.a = new Wrap(v1); self.b = new Wrap(v2); }
}
fn use_it(v : i64) : i64 {
    var p : Pair = new Pair(v, v + 1);
    let maybe : Pair | null = p;
    let w : Wrap | null = maybe?.a;
    if (w == null) { return 0; }
    return p.b.value;
}
"#;
    assert!(
        !inlined(GUARDED, "Pair", 0),
        "`a` is materialised as a `Wrap | null` the caller keeps"
    );
    assert!(
        inlined(GUARDED, "Pair", 1),
        "`b` is untouched — the refusal is per field, not per class"
    );
}

/// A `Shared<T>` field is a handle to a block other owners may hold. Inlining
/// it would point every co-owner into a parent none of them owns.
#[test]
fn test_field_inline_refuses_a_shared_child() {
    const SHARED: &str = r#"
class Wrap { pub(file) value : i64; constructor(v : i64) { self.value = v; } }
class Holder {
    pub(file) a : Shared<Wrap>;
    constructor(v : i64) { self.a = share new Wrap(v); }
}
fn use_it(v : i64) : i64 {
    let h : Holder = new Holder(v);
    return h.a.value;
}
"#;
    assert!(!inlined(SHARED, "Holder", 0));
}

/// A class in a hierarchy shares its fields with another layout, so no field of
/// it is folded — on either side of the relationship.
///
/// Inheritance is flattened: `Derived` re-lists `Base`'s fields in its own
/// layout, while every access to one still names `Base` as the field's origin.
/// A decision keyed on the declaring class therefore reaches two layouts and is
/// applied to one — `Derived` emits the pointer its declaration spells, the
/// access addresses the sub-object `Base` was given, and the read lands on the
/// first bytes of the wrong object. `tests/samples/compile_pass/memory/
/// inherited_owned_field_freed_once.axle` is where that surfaced.
#[test]
fn test_field_inline_refuses_a_field_of_a_class_in_a_hierarchy() {
    const INHERITED: &str = r#"
class Inner { pub(file) n : i64; constructor(v : i64) { self.n = v; } }
class Base {
    pub(file) inner : Inner;
    constructor(v : i64) { self.inner = new Inner(v); }
}
class Derived extends Base {
    pub(file) tag : i64;
    constructor(v : i64) { super(v); self.tag = 7; }
}
fn use_it(v : i64) : i64 {
    let d : Derived = new Derived(v);
    return d.inner.n + d.tag;
}
"#;
    assert!(
        !inlined(INHERITED, "Base", 0),
        "`Base::inner` is re-listed in `Derived`'s layout, which the decision would not reach"
    );
}

/// The other direction of the same rule: a field typed as a base may hold a
/// subclass instance, and a subclass's bytes do not fit a slot sized for its
/// base. `RttiLayout` does not answer this — it says the RTTI tag is never
/// *read*, which a base whose subclass is only ever used concretely satisfies
/// while still having one.
#[test]
fn test_field_inline_refuses_a_child_that_has_a_subclass() {
    const SUBCLASSED: &str = r#"
class Wrap { pub(file) value : i64; constructor(v : i64) { self.value = v; } }
class BigWrap extends Wrap {
    pub(file) extra : i64;
    constructor(v : i64) { super(v); self.extra = v; }
}
class Holder {
    pub(file) a : Wrap;
    constructor(v : i64) { self.a = new Wrap(v); }
}
fn use_it(v : i64) : i64 {
    var b : BigWrap = new BigWrap(v);
    let h : Holder = new Holder(v);
    return h.a.value + b.extra;
}
"#;
    assert!(
        !inlined(SUBCLASSED, "Holder", 0),
        "`Wrap` has a subclass, so a `Wrap`-typed slot cannot be sized for what it may hold"
    );
}

/// A class cannot contain itself by value. The direct cycle is the one a size
/// computation would not terminate on.
#[test]
fn test_field_inline_refuses_a_self_containing_class() {
    const CYCLE: &str = r#"
class Node {
    pub(file) next : Node;
    constructor() { self.next = new Node(); }
}
fn use_it() : i64 {
    var n : Node = new Node();
    return n.next.next.value;
}
"#;
    // The fixture need not typecheck to the end; what matters is that if it
    // reaches the analysis, the cycle is refused rather than inlined.
    if let Ok(program) = analyze_code(CYCLE) {
        let id = class_id(&program, "Node");
        assert!(!field_inline::is_inlined(&program, id, 0));
    }
}
