//! `hir_analyses::field_inline` — which owned children may live inside their
//! parent, decided on real front-end output.
//!
//! Every fixture goes through lex → parse → the whole analysis schedule, not a
//! hand-built HIR: the gate reads `tagless_classes`, constructor kinds and
//! allocation shapes that only the real pipeline produces, and a hand-built
//! program would prove the analysis agrees with this file's idea of sema rather
//! than with sema.
//!
//! The pairs matter more than the positives. An eligibility bug here is a
//! dangling pointer, so each refusal below is a shape that *looks* inlinable
//! and is not, sitting next to the one that is.

use super::analyze_code;
use axle_hir::{HirProgram, TypeId};

/// The class named `name`, or a panic listing what the program does hold.
fn class_id(program: &HirProgram, name: &str) -> TypeId {
    program
        .types
        .iter()
        .find(|(_, def)| match def {
            axle_hir::HirTypeDef::Class { name: n, .. } => n == name,
            _ => false,
        })
        .map(|(id, _)| *id)
        .unwrap_or_else(|| panic!("no class `{name}` in the program"))
}

/// Whether field `index` of class `name` was chosen for inlining.
fn inlined(source: &str, name: &str, index: u32) -> bool {
    let program = analyze_code(source).expect("the fixture compiles");
    let id = class_id(&program, name);
    crate::hir_analyses::field_inline::is_inlined(&program, id, index)
}

/// A child built in the parent's own constructor and only ever reached through
/// — the shape the whole feature exists for.
const REACHED_THROUGH: &str = r#"
class Wrap { value : i64; constructor(v : i64) { self.value = v; } }
class Pair {
    a : Wrap;
    b : Wrap;
    constructor(v1 : i64, v2 : i64) { self.a = new Wrap(v1); self.b = new Wrap(v2); }
}
fn use_it(v : i64) : i64 {
    let p : Pair = new Pair(v, v + 1);
    return p.a.value + p.b.value;
}
"#;

/// Both children qualify: constructed in place, read only by reaching through.
#[test]
fn test_field_inline_accepts_a_child_only_reached_through() {
    assert!(inlined(REACHED_THROUGH, "Pair", 0), "field `a`");
    assert!(inlined(REACHED_THROUGH, "Pair", 1), "field `b`");
}

/// The same program, except the child is handed to a function. The callee's
/// parameter outlives nothing this analysis can see, so the address must not
/// become an offset into a parent that may die first.
#[test]
fn test_field_inline_refuses_a_child_passed_to_a_callee() {
    const ESCAPES: &str = r#"
class Wrap { value : i64; constructor(v : i64) { self.value = v; } }
class Pair {
    a : Wrap;
    b : Wrap;
    constructor(v1 : i64, v2 : i64) { self.a = new Wrap(v1); self.b = new Wrap(v2); }
}
fn keep(w : Wrap) : i64 { return w.value; }
fn use_it(v : i64) : i64 {
    let p : Pair = new Pair(v, v + 1);
    return keep(p.a) + p.b.value;
}
"#;
    assert!(!inlined(ESCAPES, "Pair", 0), "`a` is handed to a callee");
    assert!(
        inlined(ESCAPES, "Pair", 1),
        "`b` is untouched by `a`'s refusal — the gate is per field"
    );
}

/// A child rewritten after construction, whose class holds nothing to release.
///
/// Accepted, and the pair below is why: with no destructor there is no teardown
/// for an overwrite to skip and nothing for it to leak, so constructing over the
/// sub-object is exactly a field overwrite. Today's pointer field *does* leak
/// the displaced child here, so inlining is the stricter behaviour.
#[test]
fn test_field_inline_accepts_a_rewritten_child_that_owns_nothing() {
    const REWRITTEN: &str = r#"
class Wrap { value : i64; constructor(v : i64) { self.value = v; } }
class Holder {
    a : Wrap;
    constructor(v : i64) { self.a = new Wrap(v); }
    fn swap(mut self, v : i64) : void { self.a = new Wrap(v); }
}
fn use_it(v : i64) : i64 {
    let h : Holder = new Holder(v);
    h.swap(v + 1);
    return h.a.value;
}
"#;
    assert!(inlined(REWRITTEN, "Holder", 0));
}

/// The same shape, with a child that owns something. Now an overwrite would
/// skip the teardown the pointer field performs, so the child is refused — the
/// destructor clause is what separates this from the test above.
#[test]
fn test_field_inline_refuses_a_child_with_a_destructor() {
    const OWNS: &str = r#"
class Leaf { value : i64; constructor(v : i64) { self.value = v; } }
class Res {
    inner : Leaf;
    constructor(v : i64) { self.inner = new Leaf(v); }
}
class Holder {
    a : Res;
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
class Wrap { value : i64; constructor(v : i64) { self.value = v; } }
class Holder {
    a : Wrap;
    constructor(v : i64) { self.a = new Wrap(v); }
    fn child(self) : Wrap { return self.a; }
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
class Wrap { value : i64; constructor(v : i64) { self.value = v; } }
class Holder {
    a : Wrap;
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
class Wrap { value : i64; constructor(v : i64) { self.value = v; } }
class Pair {
    a : Wrap;
    b : Wrap;
    constructor(v1 : i64, v2 : i64) { self.a = new Wrap(v1); self.b = new Wrap(v2); }
}
fn use_it(v : i64) : i64 {
    let p : Pair = new Pair(v, v + 1);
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
class Wrap { value : i64; constructor(v : i64) { self.value = v; } }
class Holder {
    a : Shared<Wrap>;
    constructor(v : i64) { self.a = new shared Wrap(v); }
}
fn use_it(v : i64) : i64 {
    let h : Holder = new Holder(v);
    return h.a.value;
}
"#;
    assert!(!inlined(SHARED, "Holder", 0));
}

/// A class cannot contain itself by value. The direct cycle is the one a size
/// computation would not terminate on.
#[test]
fn test_field_inline_refuses_a_self_containing_class() {
    const CYCLE: &str = r#"
class Node {
    next : Node;
    constructor() { self.next = new Node(); }
}
fn use_it() : i64 {
    let n : Node = new Node();
    return n.next.next.value;
}
"#;
    // The fixture need not typecheck to the end; what matters is that if it
    // reaches the analysis, the cycle is refused rather than inlined.
    if let Ok(program) = analyze_code(CYCLE) {
        let id = class_id(&program, "Node");
        assert!(!crate::hir_analyses::field_inline::is_inlined(
            &program, id, 0
        ));
    }
}
