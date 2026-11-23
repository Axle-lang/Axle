//! The bindings that read storage another binding releases.
//!
//! `let b = a;` gives the object `a` names a second name, so `drop a;` leaves
//! `b` reading a freed block, and so does `let b = h.n; drop h;` (the field's
//! storage goes with its owner) and `let b = a.me(); drop a;` (a getter that
//! hands back `self`). The lattice keys a binding by the name it was declared
//! under, so without this relation a `drop` marks one name dead and every other
//! name stays readable.
//!
//! The relation is **flow-sensitive**, unlike the may-alias relation E0283 reads
//! (`StorageNames`): that one never forgets a rebinding, which would refuse
//! `let old = head; head = head.next; drop old; head.v`, the shape every list
//! pop takes. Here a rebinding of either name ends the edges it stated, and the
//! join of two branches keeps the edges of both.
//!
//! Entry: a declaration or an assignment, with the bindings its value may be.
//! Exit: [`Dependents::released_with`], the names a release leaves dangling.
//!
//! Which way it errs: a binding of a counted or non-sharing type states no
//! edge, an alias held through an element, a loop variable or a `match` binder
//! is not followed, and a field dropped by hand poisons only the aliases of that
//! field. A missed diagnostic is the side that errs, never a refused program.

use std::collections::HashSet;

use axle_hir::{HirExpr, HirExprKind, HirFunction, HirProgram, HirType, LocalId, PlaceRef};
use axle_hir_facts::ownership::escape::for_each_value_out;
use axle_hir_facts::place::result_sources::Containment;
use axle_hir_facts::place::storage_names::{may_name_storage, StorageName};

use axle_sema_kernel::ownership::Reach;

use super::state::{BindingKey, State};
use super::tracker::Tracker;

/// Which end of an edge a walk over [`Dependents`] steps to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Toward {
    /// From an owner to the names that read its storage.
    Dependents,
    /// From a name to the bindings whose storage it reads.
    Owners,
}

/// `(dependent, owner)`: `dependent` reads storage that `owner`'s release frees.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub(super) struct Dependents {
    edges: HashSet<(BindingKey, BindingKey)>,
}

impl Dependents {
    /// Every binding that reads storage freed when `owner` is released, through
    /// any chain of edges, in a deterministic order.
    pub(super) fn released_with(&self, owner: BindingKey) -> Vec<BindingKey> {
        self.reached_from(owner, Toward::Dependents)
    }

    /// Every binding whose storage `dependent` may be, through any chain of
    /// edges, in a deterministic order: the bindings whose release frees what
    /// `dependent` reads.
    pub(super) fn owners_of(&self, dependent: BindingKey) -> Vec<BindingKey> {
        self.reached_from(dependent, Toward::Owners)
    }

    /// A binding whose storage `binding` lives inside, when there is one: an
    /// owner `binding` reaches that does not reach `binding` back.
    ///
    /// A second name for a whole object (`let b = a;`) reaches its owner both
    /// ways and is not inside it; a field or an element read into a local
    /// (`let c = o.child;`) reaches `o` one way only.
    pub(super) fn holder_of(&self, binding: BindingKey) -> Option<BindingKey> {
        self.owners_of(binding)
            .into_iter()
            .find(|owner| !self.owners_of(*owner).contains(&binding))
    }

    fn reached_from(&self, start: BindingKey, toward: Toward) -> Vec<BindingKey> {
        let mut step = Reach::new();
        for (dependent, owner) in &self.edges {
            let (from, to) = match toward {
                Toward::Dependents => (*owner, *dependent),
                Toward::Owners => (*dependent, *owner),
            };
            step.record(from, [to]);
        }
        let mut reached = step.closure_of([start]);
        reached.remove(&start);
        let mut reached: Vec<BindingKey> = reached.into_iter().collect();
        reached.sort_unstable();
        reached
    }

    /// `binding` now holds a value that may be the storage of `sources`.
    ///
    /// The edges the old value stated end, unless the new value is read out of
    /// the old one (`cursor = cursor.next`), which stays inside whatever the
    /// cursor was inside. Whatever depended on the old object keeps reading that
    /// object, not the new one, so the edges that name the binding as an owner
    /// end too.
    pub(super) fn rebind(&mut self, binding: BindingKey, sources: &[(BindingKey, Containment)]) {
        let reads_itself = sources.iter().any(|(source, _)| *source == binding);
        self.edges.retain(|(dependent, owner)| {
            *owner != binding && (reads_itself || *dependent != binding)
        });
        for (source, containment) in sources {
            if *source == binding {
                continue;
            }
            self.edges.insert((binding, *source));
            match containment {
                Containment::Whole => {
                    self.edges.insert((*source, binding));
                }
                Containment::Inside => {}
            }
        }
    }

    /// End every edge that names one of `locals`: their scope is over.
    pub(super) fn forget_locals(&mut self, locals: &[LocalId]) {
        let gone = |key: &BindingKey| matches!(key, BindingKey::Local(id) if locals.contains(id));
        self.edges
            .retain(|(dependent, owner)| !gone(dependent) && !gone(owner));
    }

    /// The edges of both branches: either path may have stated them.
    pub(super) fn union(&self, other: &Dependents) -> Dependents {
        Dependents {
            edges: self.edges.union(&other.edges).copied().collect(),
        }
    }
}

/// The locals and parameters of `f` that own what their type names: a class or
/// an array, not a counted handle (whose release only lowers a count) and not a
/// value that is copied.
pub(super) fn owning_bindings(program: &HirProgram, f: &HirFunction) -> HashSet<BindingKey> {
    let owns = |ty: &HirType| {
        let handle = ty.peel_nullable();
        may_name_storage(program, ty)
            && !handle.is_strong_refcounted()
            && !matches!(handle, HirType::HeapWeak(_))
    };
    let locals = f
        .locals
        .iter()
        .filter(|local| owns(&local.ty))
        .map(|local| BindingKey::Local(local.id));
    let params = f
        .params
        .iter()
        .filter(|param| owns(&param.ty))
        .map(|param| BindingKey::Param(param.id));
    locals.chain(params).collect()
}

/// Record that `binding` was just declared or assigned `value`.
///
/// A binding that owns nothing, and a value read out of a binding that owns
/// nothing, state no edge; a declaration without an initialiser states none
/// either but still ends the edges of what the binding held.
pub(super) fn rebind(
    t: &Tracker<'_>,
    binding: BindingKey,
    value: Option<&HirExpr>,
    state: &mut State,
) {
    let mut sources = Vec::new();
    if t.owning_bindings.contains(&binding) {
        if let Some(value) = value {
            sources_of(t, value, &mut sources);
        }
    }
    sources.retain(|(source, _)| t.owning_bindings.contains(source));
    state.dependents.rebind(binding, &sources);
}

/// The bindings whose storage `value` may be, and how: a bare binding is the
/// object itself, a field or element off it lives inside it, and a call result
/// is whatever its callee may hand back of its arguments.
fn sources_of(t: &Tracker<'_>, value: &HirExpr, out: &mut Vec<(BindingKey, Containment)>) {
    if for_each_value_out(value, |branch| sources_of(t, branch, out)) {
        return;
    }
    let leaf = value.peel_casts();
    if let HirExprKind::Call(call) = &leaf.kind {
        for (argument, via) in t.sources.named_arguments(t.program, call, &leaf.ty) {
            let mut named = Vec::new();
            sources_of(t, argument, &mut named);
            out.extend(
                named
                    .into_iter()
                    .map(|(key, held)| (key, via.through(held))),
            );
        }
        return;
    }
    let key = match StorageName::root_of(leaf) {
        Some(StorageName::Param(id)) => BindingKey::Param(id),
        Some(StorageName::Local(id)) => BindingKey::Local(id),
        Some(StorageName::SelfValue) | None => return,
    };
    let itself = matches!(
        leaf.as_place(),
        Some(PlaceRef::Param(_) | PlaceRef::Local(_))
    );
    let containment = if itself {
        Containment::Whole
    } else {
        Containment::Inside
    };
    out.push((key, containment));
}

#[cfg(test)]
mod tests {
    use super::*;

    const OWNER: BindingKey = BindingKey::Local(LocalId::new(0));
    const VIEW: BindingKey = BindingKey::Local(LocalId::new(1));
    const SECOND_VIEW: BindingKey = BindingKey::Local(LocalId::new(2));

    #[test]
    fn test_released_with_follows_an_inside_edge_one_way() {
        let mut edges = Dependents::default();
        edges.rebind(VIEW, &[(OWNER, Containment::Inside)]);
        assert_eq!(edges.released_with(OWNER), vec![VIEW]);
        assert!(edges.released_with(VIEW).is_empty());
    }

    #[test]
    fn test_released_with_follows_a_whole_edge_both_ways() {
        let mut edges = Dependents::default();
        edges.rebind(VIEW, &[(OWNER, Containment::Whole)]);
        assert_eq!(edges.released_with(OWNER), vec![VIEW]);
        assert_eq!(edges.released_with(VIEW), vec![OWNER]);
    }

    #[test]
    fn test_released_with_follows_a_chain_of_views() {
        let mut edges = Dependents::default();
        edges.rebind(VIEW, &[(OWNER, Containment::Inside)]);
        edges.rebind(SECOND_VIEW, &[(VIEW, Containment::Whole)]);
        assert_eq!(edges.released_with(OWNER), vec![VIEW, SECOND_VIEW]);
        assert_eq!(edges.released_with(SECOND_VIEW), vec![VIEW]);
    }

    #[test]
    fn test_holder_of_an_inside_view_is_its_owner() {
        let mut edges = Dependents::default();
        edges.rebind(VIEW, &[(OWNER, Containment::Inside)]);
        assert_eq!(edges.owners_of(VIEW), vec![OWNER]);
        assert_eq!(edges.holder_of(VIEW), Some(OWNER));
        assert_eq!(edges.holder_of(OWNER), None);
    }

    #[test]
    fn test_holder_of_a_second_name_for_the_whole_object_is_none() {
        let mut edges = Dependents::default();
        edges.rebind(VIEW, &[(OWNER, Containment::Whole)]);
        assert_eq!(edges.owners_of(VIEW), vec![OWNER]);
        assert_eq!(edges.holder_of(VIEW), None);
    }

    #[test]
    fn test_holder_of_follows_a_whole_alias_of_an_inside_view() {
        let mut edges = Dependents::default();
        edges.rebind(VIEW, &[(OWNER, Containment::Inside)]);
        edges.rebind(SECOND_VIEW, &[(VIEW, Containment::Whole)]);
        assert_eq!(edges.owners_of(SECOND_VIEW), vec![OWNER, VIEW]);
        assert_eq!(edges.holder_of(SECOND_VIEW), Some(OWNER));
    }

    #[test]
    fn test_rebind_to_a_fresh_value_ends_the_alias_in_both_directions() {
        let mut edges = Dependents::default();
        edges.rebind(VIEW, &[(OWNER, Containment::Whole)]);
        edges.rebind(OWNER, &[]);
        assert!(edges.released_with(OWNER).is_empty());
        assert!(edges.released_with(VIEW).is_empty());
    }

    #[test]
    fn test_rebind_to_a_part_of_itself_keeps_what_it_was_inside() {
        let mut edges = Dependents::default();
        edges.rebind(VIEW, &[(OWNER, Containment::Inside)]);
        edges.rebind(VIEW, &[(VIEW, Containment::Inside)]);
        assert_eq!(edges.released_with(OWNER), vec![VIEW]);
    }

    #[test]
    fn test_union_keeps_the_edges_of_both_branches() {
        let mut taken = Dependents::default();
        taken.rebind(VIEW, &[(OWNER, Containment::Inside)]);
        let skipped = Dependents::default();
        assert_eq!(taken.union(&skipped).released_with(OWNER), vec![VIEW]);
        assert_eq!(skipped.union(&taken), taken.union(&skipped));
    }

    #[test]
    fn test_forget_locals_ends_the_edges_of_a_scope() {
        let mut edges = Dependents::default();
        edges.rebind(VIEW, &[(OWNER, Containment::Whole)]);
        edges.forget_locals(&[LocalId::new(1)]);
        assert!(edges.released_with(OWNER).is_empty());
    }
}

/// Source-level tests: each program goes through the real front end, so the
/// edges are the ones lowering produces, and each refusal is paired with an
/// acceptance over a near-identical program.
#[cfg(test)]
mod source_tests {
    use crate::error::ErrorCode;
    use crate::hir_checks::test_support::{accepts, refusals};

    const CLASSES: &str = r#"
class Node {
    pub v : i32;
    constructor(v : i32) { self.v = v; }
    pub fn me(self) : Node { return self; }
    pub fn fresh(self) : Node { return new Node(self.v); }
    pub fn value(self) : i32 { return self.v; }
}
class Holder {
    pub n : Node;
    pub tag : i32;
    constructor(own n : Node) { self.n = n; self.tag = 0; }
    pub fn get(self) : Node { return self.n; }
}
fn pick(h : Holder) : Node { return h.n; }
"#;

    /// A source whose `main` is `body`, refused with `E0506` and nothing else.
    fn assert_read_after_release(body: &str) {
        let source = format!("{CLASSES}\nfn main() : i32 {{\n{body}\n}}\n");
        let codes = refusals(&source);
        assert!(!codes.is_empty(), "the source must be refused");
        assert!(
            codes.iter().all(|code| *code == ErrorCode::E0506),
            "{codes:?}"
        );
    }

    fn assert_accepted(body: &str) {
        let source = format!("{CLASSES}\nfn main() : i32 {{\n{body}\n}}\n");
        assert!(accepts(&source), "{:?}", refusals(&source));
    }

    #[test]
    fn test_read_of_a_let_alias_after_the_drop_of_the_original_is_e0506() {
        assert_read_after_release("let mut a : Node = new Node(1); let b = a; drop a; return b.v;");
    }

    #[test]
    fn test_read_of_the_original_after_the_drop_of_a_let_alias_is_e0506() {
        assert_read_after_release("let mut a : Node = new Node(1); let b = a; drop b; return a.v;");
    }

    #[test]
    fn test_read_of_an_assignment_alias_after_the_drop_is_e0506() {
        assert_read_after_release(
            "let mut a : Node = new Node(1); let mut b : Node = new Node(2); b = a; drop a; return b.v;",
        );
    }

    #[test]
    fn test_read_of_a_second_alias_after_the_drop_is_e0506() {
        assert_read_after_release(
            "let mut a : Node = new Node(1); let b = a; let c = b; drop a; return c.v;",
        );
    }

    #[test]
    fn test_read_of_a_field_object_after_the_drop_of_its_owner_is_e0506() {
        assert_read_after_release(
            "let mut h : Holder = new Holder(new Node(1)); let b = h.n; drop h; return b.v;",
        );
    }

    #[test]
    fn test_read_of_a_getter_result_returning_self_after_the_drop_is_e0506() {
        assert_read_after_release(
            "let mut a : Node = new Node(1); let b = a.me(); drop a; return b.v;",
        );
    }

    #[test]
    fn test_read_of_a_getter_result_returning_a_field_after_the_drop_is_e0506() {
        assert_read_after_release(
            "let mut h : Holder = new Holder(new Node(1)); let b = h.get(); drop h; return b.v;",
        );
    }

    #[test]
    fn test_read_of_a_free_function_result_after_the_drop_is_e0506() {
        assert_read_after_release(
            "let mut h : Holder = new Holder(new Node(1)); let b = pick(h); drop h; return b.v;",
        );
    }

    #[test]
    fn test_read_of_the_alias_before_the_drop_is_accepted() {
        assert_accepted(
            "let mut a : Node = new Node(1); let b = a; let n = b.v; drop a; return n;",
        );
    }

    #[test]
    fn test_alias_rebound_to_a_fresh_object_before_the_drop_is_accepted() {
        assert_accepted(
            "let mut a : Node = new Node(1); let mut b : Node = a; b = new Node(7); drop a; return b.v;",
        );
    }

    #[test]
    fn test_original_rebound_before_the_drop_of_its_old_alias_is_accepted() {
        assert_accepted(
            "let mut a : Node = new Node(1); let old = a; a = new Node(2); drop old; return a.v;",
        );
    }

    #[test]
    fn test_getter_returning_a_fresh_object_names_no_storage_of_the_receiver() {
        assert_accepted("let mut a : Node = new Node(1); let b = a.fresh(); drop a; return b.v;");
    }

    #[test]
    fn test_getter_returning_a_scalar_names_no_storage_of_the_receiver() {
        assert_accepted("let mut a : Node = new Node(1); let n = a.value(); drop a; return n;");
    }
}
