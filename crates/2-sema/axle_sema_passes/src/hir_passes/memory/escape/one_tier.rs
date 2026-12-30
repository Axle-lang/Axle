//! One tier for every object one name, or one choice, can hold.
//!
//! ```text
//! let kept : Node = c ? make(1) : new Node(2);   // the callee's object is on the heap
//! var held : Node = new Node(1); held = make(2); // so is the one stored here
//! var lent : Node = new Node(1); lent = theirs;  // this one is not ours at all
//! ```
//!
//! One release serves whichever object is there. A callee hands over a heap
//! object and nothing here can move it, so the objects made beside it stay on
//! the heap. Beside an object that already had an owner, the release runs behind
//! a flag, and a flag guards a heap release only: an object whose class runs a
//! destructor stays on the heap for it, and one with nothing to run keeps its
//! promotion. Left on the stack, neither would be released.
//!
//! Entry: one body, and what each call hands over. Exit: the objects
//! [`super::stamp`] marks [`AllocEscape::SharesAHeapSlot`], for want of a
//! stronger verdict.

use std::collections::{HashMap, HashSet};

use axle_hir_core::ids::{HirNodeId, LocalId, TypeId};
#[cfg(doc)]
use axle_hir_core::verdict::AllocEscape;

use axle_hir::expr::{HirExpr, HirExprKind, HirLValue};
use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};
use axle_hir::visitor::{walk_hir_expr, walk_hir_stmt, HirVisit};

use axle_sema_facts::ownership::provenance::Premises;
use axle_sema_kernel::dataflow;

use crate::hir_passes::memory::drop_insertion::CalleeReturns;

/// The objects of `block` that share a name or a choice with one made elsewhere,
/// as the module documentation lays out. `torn_down` names the classes that run
/// a destructor.
pub(super) fn objects_beside_one_made_elsewhere(
    block: &HirBlock,
    callees: CalleeReturns<'_>,
    torn_down: &HashSet<TypeId>,
) -> HashSet<HirNodeId> {
    let mut walk = PlacesWalk {
        callees,
        torn_down,
        names: HashMap::new(),
        choices: Vec::new(),
    };
    walk.visit_block(block);
    walk.follow_the_names();
    walk.names
        .into_values()
        .chain(walk.choices)
        .flat_map(PlaceContents::objects_kept_on_the_heap)
        .collect()
}

/// What one place may hold over the body.
#[derive(Default)]
struct PlaceContents {
    /// The `new` objects put there.
    objects: Vec<HirNodeId>,
    /// Those of `objects` whose class runs a destructor.
    torn_down: Vec<HirNodeId>,
    /// Whether an object put there is on the heap whatever this body decides: a call hands
    /// it over, or a block of the value made it and gives it by its name.
    receives_a_heap_object: bool,
    /// Whether an object put there already had an owner, outside this body or
    /// on the other branch of a choice.
    receives_owned_elsewhere: bool,
    /// The names whose object is put there.
    copied_names: Vec<LocalId>,
}

impl PlaceContents {
    fn objects_kept_on_the_heap(self) -> Vec<HirNodeId> {
        match (self.receives_a_heap_object, self.receives_owned_elsewhere) {
            (true, _) => self.objects,
            (false, true) => self.torn_down,
            (false, false) => Vec::new(),
        }
    }
}

struct PlacesWalk<'a> {
    callees: CalleeReturns<'a>,
    torn_down: &'a HashSet<TypeId>,
    /// What each local holds, whichever declaration or store put it there.
    names: HashMap<LocalId, PlaceContents>,
    /// What each choice picks from.
    choices: Vec<PlaceContents>,
}

impl PlacesWalk<'_> {
    /// Add what `value` may be to `place`.
    ///
    /// A name stored on its own (`prev = cur`) is followed to what it holds: the
    /// object may be one of this body's, and then shares the tier of the others.
    /// Chosen against an object made in the other branch, it is another owner's,
    /// unless the branch itself declares it: nobody else then holds what it yields.
    fn put(&self, value: &HirExpr, place: &mut PlaceContents) {
        let leaves = value.value_leaves_through_casts();
        let declared_inside = value.locals_declared_within();
        let makes_an_object = leaves
            .iter()
            .any(|leaf| matches!(leaf.kind, HirExprKind::HeapAlloc(_)));
        for leaf in leaves {
            if matches!(leaf.kind, HirExprKind::HeapAlloc(_)) {
                place.objects.push(leaf.id);
                if self.runs_a_destructor(leaf) {
                    place.torn_down.push(leaf.id);
                }
            }
            place.receives_a_heap_object |= self.callees.hands_over_value(leaf);
            match &leaf.kind {
                HirExprKind::Local(name) if !makes_an_object || declared_inside.contains(name) => {
                    place.copied_names.push(*name);
                    place.receives_a_heap_object |= declared_inside.contains(name);
                }
                _ => {
                    place.receives_owned_elsewhere |=
                        self.callees.provenance_of(leaf).may_have_another_holder();
                }
            }
        }
    }

    fn runs_a_destructor(&self, object: &HirExpr) -> bool {
        object
            .ty
            .peel_class_id()
            .is_some_and(|class| self.torn_down.contains(&class))
    }

    fn put_in_name(&mut self, name: LocalId, value: &HirExpr) {
        let mut contents = self.names.remove(&name).unwrap_or_default();
        self.put(value, &mut contents);
        self.names.insert(name, contents);
    }

    /// Give each name, then each choice, what the names copied into it hold.
    ///
    /// A callee's object also reaches the other way: `let mine = new Node(2); held = mine;`
    /// puts the object of `mine` in `held`, where the release that serves the callee's one
    /// serves it too.
    fn follow_the_names(&mut self) {
        let mut copied_into: HashMap<LocalId, Vec<LocalId>> = HashMap::new();
        for (name, held) in &self.names {
            for source in &held.copied_names {
                copied_into.entry(*source).or_default().push(*name);
            }
        }
        let copies_of = |name: LocalId| copied_into.get(&name).cloned().unwrap_or_default();
        let copies_and_sources_of = |name: LocalId| {
            let mut linked = copies_of(name);
            let held = self.names.get(&name);
            linked.extend(held.into_iter().flat_map(|held| &held.copied_names));
            linked
        };
        let beside_a_heap_object = dataflow::propagate(
            self.names_that(|held| held.receives_a_heap_object),
            copies_and_sources_of,
        );
        let owned_elsewhere = dataflow::propagate(
            self.names_that(|held| held.receives_owned_elsewhere),
            copies_of,
        );
        for (name, held) in &mut self.names {
            held.receives_a_heap_object |= beside_a_heap_object.contains(name);
            held.receives_owned_elsewhere |= owned_elsewhere.contains(name);
        }
        for choice in &mut self.choices {
            let picks_from = |names: &HashSet<LocalId>| {
                choice.copied_names.iter().any(|name| names.contains(name))
            };
            let from_the_heap = picks_from(&beside_a_heap_object);
            let from_another_owner = picks_from(&owned_elsewhere);
            choice.receives_a_heap_object |= from_the_heap;
            choice.receives_owned_elsewhere |= from_another_owner;
        }
    }

    fn names_that(&self, holds: fn(&PlaceContents) -> bool) -> Vec<LocalId> {
        let holding = self.names.iter().filter(|(_, held)| holds(held));
        holding.map(|(name, _)| *name).collect()
    }

    fn put_in_choice(&mut self, choice: &HirExpr) {
        let mut contents = PlaceContents::default();
        self.put(choice, &mut contents);
        self.choices.push(contents);
    }
}

impl HirVisit for PlacesWalk<'_> {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if let HirStmtKind::VariableDecl(decl) = &stmt.kind {
            if let Some(init) = &decl.init {
                self.put_in_name(decl.local, init);
            }
        }
        walk_hir_stmt(self, stmt);
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        if expr.is_branching_value() {
            self.put_in_choice(expr);
        }
        if let HirExprKind::Assign(store) = &expr.kind {
            if let HirLValue::Local(name) = &store.target {
                self.put_in_name(*name, &store.value);
            }
        }
        walk_hir_expr(self, expr);
    }
}

#[cfg(test)]
mod tests {
    use crate::hir_passes::memory::escape::tests::{tiers, HEAP, STACK};
    use crate::tests::{analyze_code_uninlined, user_fn};

    const CLASSES: &str =
        "class Noisy { pub v : i32; Noisy(v : i32) { self.v = v; } drop() { self.v = -1; } }
class Plain { pub v : i32; Plain(v : i32) { self.v = v; } }
class Holder { pub kept : Noisy; Holder(own kept : Noisy) { self.kept = kept; } }
fn made(v : i32) : Plain { if (v > 9) { println(\"\"); } return new Plain(v); }
fn raises(v : i32) : Plain !Exception { if (v > 9) { throw Exception(\"\"); } return new Plain(v); }
fn read(n : Plain) : i32 { return n.v; }
";

    /// How many objects of `f` stand on the stack.
    fn stack_objects(function: &str) -> usize {
        let program = analyze_code_uninlined(&format!("{CLASSES}{function}"));
        tiers(user_fn(&program, "f"))
            .into_iter()
            .filter(|tier| *tier == STACK)
            .count()
    }

    /// How many objects of `f` stand on the heap.
    fn heap_objects(function: &str) -> usize {
        let program = analyze_code_uninlined(&format!("{CLASSES}{function}"));
        tiers(user_fn(&program, "f"))
            .into_iter()
            .filter(|tier| *tier == HEAP)
            .count()
    }

    /// Both objects are this body's: whatever tier holds them, it is one.
    #[test]
    fn test_one_tier_a_name_stored_from_another_name_of_this_body_stays_off_the_heap() {
        assert_eq!(
            heap_objects(
                "fn f() : i32 {
    var prev = new Noisy(1);
    let cur = new Noisy(2);
    prev = cur;
    return prev.v;
}"
            ),
            0
        );
    }

    /// The object is named before it is stored where a callee's one was: one release
    /// serves both, so it leaves the frame as if the store had made it.
    #[test]
    fn test_one_tier_a_named_object_stored_beside_a_calls_leaves_the_frame() {
        let bodies = [
            "var n = made(1); if (c > 0) { let mine = new Plain(2); n = mine; } return n.v;",
            "var n = made(1); if (c > 0) { let mine = new Plain(2); let again = mine; n = again; } return n.v;",
            "let mine = new Plain(2); let n = c > 0 ? mine : made(1); return n.v;",
        ];
        for body in bodies {
            let function = format!("fn f(c : i32) : i32 {{ {body} }}");
            assert_eq!(heap_objects(&function), 1, "{body}");
        }
    }

    /// What a block of an arm makes and names leaves that block on the heap, and the object
    /// the name held before shares its release.
    #[test]
    fn test_one_tier_an_object_replaced_by_what_an_arm_builds_leaves_the_frame() {
        assert_eq!(
            heap_objects(
                "fn f(c : i32) : i32 {
    var n = new Plain(9);
    n = match c { 1 => new Plain(1), _ => { let mine = new Plain(2); mine; }, };
    return n.v;
}"
            ),
            3
        );
    }

    /// A parameter is nobody's to release here: the object keeps its own name's release.
    #[test]
    fn test_one_tier_a_named_object_stored_over_a_parameter_stays_in_the_frame() {
        assert_eq!(
            heap_objects(
                "fn f(c : i32, mut lent : Plain) : i32 {
    let mine = new Plain(2);
    var n = lent;
    if (c > 0) { n = mine; }
    return n.v;
}"
            ),
            0
        );
    }

    /// The parameter reaches `n` through `through`.
    #[test]
    fn test_one_tier_a_parameter_is_followed_through_the_names_that_copy_it() {
        assert_eq!(
            heap_objects(
                "fn f(c : i32, mut lent : Noisy) : i32 {
    var n = new Noisy(1);
    var through = lent;
    if (c > 0) { n = through; }
    return n.v;
}"
            ),
            1
        );
    }

    #[test]
    fn test_one_tier_a_torn_down_object_in_a_name_later_lent_a_parameter_leaves_the_stack() {
        assert_eq!(
            stack_objects(
                "fn f(c : i32, mut lent : Noisy) : i32 {
    var n = new Noisy(1);
    if (c > 0) { n = lent; }
    return n.v;
}"
            ),
            0
        );
    }

    #[test]
    fn test_one_tier_a_torn_down_object_chosen_against_a_field_leaves_the_stack() {
        assert_eq!(
            stack_objects(
                "fn f(c : i32, holder : Holder) : i32 {
    let n = c > 0 ? new Noisy(1) : holder.kept;
    return n.v;
}"
            ),
            0
        );
    }

    #[test]
    fn test_one_tier_an_object_beside_a_calls_leaves_the_stack_whatever_its_class() {
        assert_eq!(
            stack_objects(
                "fn f(c : i32) : i32 { let n = c > 0 ? new Plain(1) : made(2); return n.v; }"
            ),
            0
        );
    }

    /// The name the `catch` fills holds the callee's object on one path. The three
    /// objects the choice can give are released by one name.
    #[test]
    fn test_one_tier_an_object_beside_a_call_behind_a_catch_leaves_the_stack() {
        let bodies = [
            "let n = c > 0 ? new Plain(1) : (raises(c) catch _ { new Plain(2); }); return n.v;",
            "return read(c > 0 ? (raises(c) catch _ { new Plain(2); }) : new Plain(1));",
            "var n = new Plain(1); n = c > 0 ? new Plain(2) : (raises(c) catch _ { new Plain(3); }); return n.v;",
        ];
        for body in bodies {
            let function = format!("fn f(c : i32) : i32 {{ {body} }}");
            assert_eq!(stack_objects(&function), 0, "{body}");
        }
    }

    /// A `match` that hands out a payload leaves it to the enum: the name is the
    /// pattern's, and nothing the arm made.
    #[test]
    fn test_one_tier_a_torn_down_object_beside_a_payload_leaves_the_stack() {
        assert_eq!(
            stack_objects(
                "enum Slot { Full(Noisy), Empty, }
fn f(slot : Slot) : i32 {
    let n = match slot { Full(kept) => kept, Empty => new Noisy(1), };
    return n.v;
}"
            ),
            0
        );
    }

    /// Nothing runs when it dies, so no release has to tell the two apart.
    #[test]
    fn test_one_tier_an_object_with_no_destructor_beside_a_parameter_keeps_the_stack() {
        assert_eq!(
            stack_objects(
                "fn f(c : i32, lent : Plain) : i32 {
    let n = c > 0 ? new Plain(1) : lent;
    return n.v;
}"
            ),
            1
        );
    }

    #[test]
    fn test_one_tier_two_objects_of_this_body_keep_the_stack() {
        assert_eq!(
            stack_objects(
                "fn f(c : i32) : i32 { let n = c > 0 ? new Noisy(1) : new Noisy(2); return n.v; }"
            ),
            2
        );
    }
}
