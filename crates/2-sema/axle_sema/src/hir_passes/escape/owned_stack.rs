//! Owned-child stack promotion — runs **after**
//! [`super::promoter::StackPromoter`] and **before**
//! [`super::arena::promote_arena_allocations`].
//!
//! ## The tier a child follows
//!
//! An inlined owned container (`ctor_inline` spliced its constructor body at
//! the `let` site, so the container's `new C(..)` and its `self.field = new
//! Child(..)` stores sit inline) whose alloc the stack pass promoted to
//! `StackAlloc` is provably frame-confined. Its single-write owned-heap
//! **leaf** children are reachable only through it, so they share its
//! lifetime: they belong on the **stack** too, where LLVM's SROA dissolves
//! them to registers — an arena child would stay opaque (thread-local cursor
//! + per-frame `mark`/`reset`) and block that elimination.
//!
//! This step rewrites each such child `HeapAlloc`→`StackAlloc` and records the
//! container by stamping [`axle_hir::HirLocal::frame_reclaims_owned_graph`].
//! Because the
//! whole owned graph is now stack-resident, the container's synthesised
//! destructor (which would `libc::free` each child) is elided in lockstep by
//! `drop_insertion` — a free of a stack pointer would corrupt the frame, and
//! eliding the dtor is also what unblocks SROA on the container alloca (the
//! `Container::__dtor(&self)` call would otherwise take the alloca's address).
//!
//! ## Why no fixpoint is needed
//!
//! The container being `StackAlloc` is the escape proof: any path that would
//! let a child outlive the frame reads it out of a pointer field, which
//! `peel_escape_receiver` routes back to the container receiver, forcing the
//! container itself to escape — so it would not be `StackAlloc`. A stack
//! container therefore guarantees its owned children are frame-confined.
//!
//! ## The atomic gate
//!
//! A container qualifies **only if every** owned-heap field is written exactly
//! once with a `HeapAlloc` of a leaf class (no destructor). Promotion and the
//! dtor-elision record happen together, so membership in
//! `frame_reclaims_owned_graph` ⟺ every owned child is stack. Single-write is
//! mandatory twice over: a reassigned owned field's displaced value is freed by
//! `drop_insertion::field_store` via `libc::free` before its overwrite (a stack
//! pointer must never reach that free), and the scope-exit dtor is
//! all-or-nothing. A write is a write
//! whichever operator made it: the scan counts `Assign` and `Compound`
//! stores alike, so the gate reads every write a field receives.

use std::collections::{HashMap, HashSet};
use std::mem;

use axle_hir::visitor::{walk_hir_expr, walk_hir_expr_mut, walk_hir_stmt, HirVisit, HirVisitMut};
use axle_hir::{
    HirBlock, HirExpr, HirExprKind, HirLValue, HirNodeId, HirProgram, HirStmt, HirStmtKind,
    HirTypeDef, LocalId, TypeId,
};

use super::owned_util::{collect_destructor_classes, owned_heap_field_indices};

/// Promote the single-write owned-heap leaf children of every frame-confined
/// (`StackAlloc`) inlined container to `StackAlloc`, and record each such
/// container so `drop_insertion` elides its destructor. See the module docs.
pub(super) fn promote_owned_children_to_stack(program: &mut HirProgram) {
    let classes_with_dtor = collect_destructor_classes(program);
    let HirProgram {
        functions,
        inlined_ctor_sites,
        types,
        ..
    } = program;

    for f in functions.iter_mut() {
        // Same skips as the stack / arena passes: async bodies suspend by
        // returning (a stack promotion would die at every suspend), native
        // fns have no body, and a carried stdlib body already had its
        // cleanup placed against the un-promoted shape.
        if f.is_async || f.is_native || f.carried_body {
            continue;
        }
        let mut elided: HashSet<LocalId> = HashSet::new();
        let rewrite = plan_promotions(
            &f.body,
            inlined_ctor_sites,
            types,
            &classes_with_dtor,
            &mut elided,
        );
        // Stamped on the binding, not filed in a program set keyed on
        // `(FunctionId, LocalId)`: the fact is about this binding, and a set
        // keyed on ids loses its entry the moment a pass re-materialises the
        // node — a miss there reads exactly like a container that was never
        // elided, and its destructor then frees stack slots.
        for l in f.locals.iter_mut() {
            l.frame_reclaims_owned_graph = elided.contains(&l.id);
        }
        if !rewrite.is_empty() {
            ChildPromoter { rewrite }.visit_block(&mut f.body);
        }
    }
}

/// Scan `block`, and for every qualifying inlined stack container record it in
/// `elided` and return the `(local, field_index)` child stores to rewrite.
fn plan_promotions(
    block: &HirBlock,
    inlined_ctor_sites: &HashSet<HirNodeId>,
    types: &[(TypeId, HirTypeDef)],
    classes_with_dtor: &HashSet<TypeId>,
    elided: &mut HashSet<LocalId>,
) -> HashSet<(u32, u32)> {
    let mut scan = Scan {
        sites: inlined_ctor_sites,
        container_class: HashMap::new(),
        stores: HashMap::new(),
    };
    scan.visit_block(block);

    let mut rewrite: HashSet<(u32, u32)> = HashSet::new();
    for (local, class) in &scan.container_class {
        let owned = owned_heap_field_indices(types, *class);
        if owned.is_empty() {
            continue;
        }
        // Atomic gate: every owned-heap field is written exactly once with a
        // `HeapAlloc` of a leaf class (no destructor of its own).
        let qualifies = owned.iter().all(|i| match scan.stores.get(&(*local, *i)) {
            Some(store) => {
                store.count == 1
                    && store
                        .heap_leaf_class
                        .is_some_and(|c| !classes_with_dtor.contains(&c))
            }
            None => false,
        });
        if qualifies {
            elided.insert(LocalId::new(*local));
            for i in &owned {
                rewrite.insert((*local, *i));
            }
        }
    }
    rewrite
}

/// The RHS facts of a container field's store(s): how many times the field is
/// written, and — when the (single) store is a `HeapAlloc` — the class it
/// constructs (else `None`).
#[derive(Default)]
struct FieldStore {
    count: usize,
    heap_leaf_class: Option<TypeId>,
}

/// One body walk collecting each inlined stack container local's class and the
/// per-field store facts.
struct Scan<'a> {
    sites: &'a HashSet<HirNodeId>,
    container_class: HashMap<u32, TypeId>,
    stores: HashMap<(u32, u32), FieldStore>,
}

impl HirVisit for Scan<'_> {
    fn visit_stmt(&mut self, s: &HirStmt) {
        if let HirStmtKind::VariableDecl(d) = &s.kind {
            if let Some(init) = &d.init {
                // Only a container the stack pass left as `StackAlloc` is a
                // frame-confined owner; a `HeapAlloc` container escaped, so its
                // children must stay heap.
                if self.sites.contains(&init.id) {
                    if let HirExprKind::StackAlloc(a) = &init.kind {
                        self.container_class.insert(d.local.0, a.ty);
                    }
                }
            }
        }
        walk_hir_stmt(self, s);
    }

    fn visit_expr(&mut self, e: &HirExpr) {
        // A plain and a compound assignment are both writes to the field.
        // The count must see every one: a field written once plainly and
        // again by a compound would otherwise pass the single-write gate
        // with its superseded value still bound for `field_store`'s free.
        let store = match &e.kind {
            HirExprKind::Assign(a) => Some((&a.target, Some(&a.value))),
            // A compound is a write, but its operand is not what the field
            // ends up holding — `p.f op= v` stores `old op v`. So it counts,
            // and it characterises nothing: reading a class off `v` would
            // name a value the slot never holds.
            HirExprKind::Compound(c) => Some((&c.target, None)),
            _ => None,
        };
        if let Some((
            HirLValue::Field {
                receiver, index, ..
            },
            value,
        )) = store
        {
            if let HirExprKind::Local(id) = &receiver.kind {
                let entry = self.stores.entry((id.0, *index)).or_default();
                entry.count += 1;
                // The class is meaningful only for a single HeapAlloc
                // store; a second store keeps `count > 1`, which the gate
                // rejects regardless of the class recorded here.
                entry.heap_leaf_class = value.and_then(|v| match &v.kind {
                    HirExprKind::HeapAlloc(alloc) => Some(alloc.ty),
                    _ => None,
                });
            }
        }
        walk_hir_expr(self, e);
    }
}

/// Rewrites the planned `(local, field_index)` child `HeapAlloc` stores to
/// `StackAlloc`, carrying the shared allocation payload (mirror of
/// [`super::promoter::StackPromoter`]).
struct ChildPromoter {
    rewrite: HashSet<(u32, u32)>,
}

impl HirVisitMut for ChildPromoter {
    fn visit_expr(&mut self, expr: &mut HirExpr) {
        walk_hir_expr_mut(self, expr);
        let HirExprKind::Assign(a) = &mut expr.kind else {
            return;
        };
        let HirLValue::Field {
            receiver, index, ..
        } = &a.target
        else {
            return;
        };
        let HirExprKind::Local(id) = &receiver.kind else {
            return;
        };
        if !self.rewrite.contains(&(id.0, *index)) {
            return;
        }
        if matches!(a.value.kind, HirExprKind::HeapAlloc(_)) {
            let old = mem::replace(&mut a.value.kind, HirExprKind::Error);
            if let HirExprKind::HeapAlloc(alloc) = old {
                // Type annotation stays `HeapOwned`: codegen dispatches on
                // kind, and a stack-allocated instance is still an owned value.
                a.value.kind = HirExprKind::StackAlloc(alloc);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use axle_common::Mutability;
    use axle_diagnostics::Span;
    use axle_hir::{
        AccessBytes, ArithOp, CompoundOp, FunctionId, HirAllocStrategy, HirAllocation,
        HirAssignExpr, HirCompoundExpr, HirExpr, HirField, HirFunction, HirFunctionKind, HirLValue,
        HirLocal, HirType, HirVariableDecl, ParamId, Visibility,
    };

    use super::*;

    fn sp() -> Span {
        Span::dummy()
    }

    const PAIR: TypeId = TypeId::new(0);
    const WRAP: TypeId = TypeId::new(1);
    const CONTAINER_SITE: u32 = 10;

    fn wrap_owned_ty() -> HirType {
        HirType::HeapOwned(Box::new(HirType::User(WRAP)))
    }

    fn class(name: &str, fields: Vec<HirField>) -> HirTypeDef {
        HirTypeDef::Class {
            name: name.into(),
            base: None,
            traits: Vec::new(),
            fields,
            methods: Vec::new(),
            type_params: Vec::new(),
            type_args: Vec::new(),
            template_id: None,
            span: sp(),
            facts: Default::default(),
        }
    }

    fn owned_field(name: &str) -> HirField {
        HirField {
            name: name.into(),
            ty: wrap_owned_ty(),
            span: sp(),
            visibility: Visibility::Public,
        }
    }

    fn alloc(id: u32, ty: TypeId, stack: bool) -> HirExpr {
        let payload = HirAllocation {
            escape: Default::default(),
            ctor: Default::default(),
            ty,
            args: vec![],
            strategy: HirAllocStrategy::default(),
            unwind: Default::default(),
        };
        let kind = if stack {
            HirExprKind::StackAlloc(payload)
        } else {
            HirExprKind::HeapAlloc(payload)
        };
        HirExpr::new(
            HirNodeId::new(id),
            sp(),
            HirType::HeapOwned(Box::new(HirType::User(ty))),
            kind,
        )
    }

    /// `p.field<index> = new Wrap()` (a `HeapAlloc` store), node-id `child_id`.
    fn field_store(index: u32, child_id: u32) -> HirStmt {
        let target = HirLValue::Field {
            receiver: Box::new(HirExpr::new(
                HirNodeId::new(100 + index),
                sp(),
                HirType::HeapOwned(Box::new(HirType::User(PAIR))),
                HirExprKind::Local(LocalId::new(0)),
            )),
            index,
            origin: PAIR,
            bytes: AccessBytes::default(),
        };
        let assign = HirExpr::new(
            HirNodeId::new(child_id),
            sp(),
            wrap_owned_ty(),
            HirExprKind::Assign(HirAssignExpr {
                target,
                value: Box::new(alloc(child_id, WRAP, false)),
            }),
        );
        HirStmt::new(HirStmtKind::Expression(assign), sp())
    }

    /// `p.field<index> += new Wrap()` — a compound write to the same slot; the
    /// operator is irrelevant to the count.
    fn field_compound_store(index: u32, child_id: u32) -> HirStmt {
        let target = HirLValue::Field {
            receiver: Box::new(HirExpr::new(
                HirNodeId::new(100 + index),
                sp(),
                HirType::HeapOwned(Box::new(HirType::User(PAIR))),
                HirExprKind::Local(LocalId::new(0)),
            )),
            index,
            origin: PAIR,
            bytes: AccessBytes::default(),
        };
        let compound = HirExpr::new(
            HirNodeId::new(child_id),
            sp(),
            wrap_owned_ty(),
            HirExprKind::Compound(HirCompoundExpr {
                op: CompoundOp::Arith(ArithOp::Add),
                target,
                value: Box::new(alloc(child_id, WRAP, false)),
            }),
        );
        HirStmt::new(HirStmtKind::Expression(compound), sp())
    }

    /// A program with a `Pair { a, b : Wrap }` container built inline at
    /// `local#0` and its two owned children stored through single field
    /// writes. `stores` supplies the child-store statements so a test can vary
    /// the write count.
    fn program_with(stores: Vec<HirStmt>, wrap_has_dtor: bool) -> HirProgram {
        let mut prog = HirProgram::new();
        prog.types.push((
            PAIR,
            class("Pair", vec![owned_field("a"), owned_field("b")]),
        ));
        prog.types.push((WRAP, class("Wrap", vec![])));

        let mut body_stmts = vec![HirStmt::new(
            HirStmtKind::VariableDecl(HirVariableDecl {
                local: LocalId::new(0),
                name: "p".into(),
                ty: HirType::HeapOwned(Box::new(HirType::User(PAIR))),
                init: Some(alloc(CONTAINER_SITE, PAIR, true)),
                mutability: Mutability::Mutable,
            }),
            sp(),
        )];
        body_stmts.extend(stores);

        prog.push_function(HirFunction {
            kind: HirFunctionKind::Free,
            id: FunctionId::new(0),
            name: "f".into(),
            body: HirBlock::new(body_stmts, sp()),
            // The binding list the real lowering builds. The elision verdict
            // is stamped on it, so a body without one is a shape sema never
            // produces — and a test built that way would report the verdict
            // missing whatever the pass decided.
            locals: vec![HirLocal::new(
                LocalId::new(0),
                "p".into(),
                HirType::HeapOwned(Box::new(HirType::User(PAIR))),
                sp(),
            )],
            span: sp(),
            ..Default::default()
        });
        // A synth dtor for the Pair container (it owns Wrap fields) — present
        // in the real pipeline; irrelevant to the child gate but realistic.
        prog.push_function(HirFunction {
            kind: HirFunctionKind::Destructor {
                class: PAIR,
                self_param: ParamId::new(0),
            },
            id: FunctionId::new(1),
            name: "Pair::__dtor".into(),
            body: HirBlock::new(vec![], sp()),
            span: sp(),
            ..Default::default()
        });
        if wrap_has_dtor {
            prog.push_function(HirFunction {
                kind: HirFunctionKind::Destructor {
                    class: WRAP,
                    self_param: ParamId::new(0),
                },
                id: FunctionId::new(2),
                name: "Wrap::__dtor".into(),
                body: HirBlock::new(vec![], sp()),
                span: sp(),
                ..Default::default()
            });
        }
        prog.inlined_ctor_sites
            .insert(HirNodeId::new(CONTAINER_SITE));
        prog
    }

    fn child_store_kinds(prog: &HirProgram) -> Vec<&'static str> {
        prog.functions[0].body.stmts[1..]
            .iter()
            .map(|s| {
                let HirStmtKind::Expression(e) = &s.kind else {
                    return "?";
                };
                let HirExprKind::Assign(a) = &e.kind else {
                    return "?";
                };
                match a.value.kind {
                    HirExprKind::StackAlloc(_) => "stack",
                    HirExprKind::HeapAlloc(_) => "heap",
                    _ => "?",
                }
            })
            .collect()
    }

    /// The bindings this pass stamped, read back off the nodes themselves.
    fn elided_locals(prog: &HirProgram) -> Vec<LocalId> {
        prog.functions
            .iter()
            .flat_map(|f| f.locals.iter())
            .filter(|l| l.frame_reclaims_owned_graph)
            .map(|l| l.id)
            .collect()
    }

    /// The two single-write owned leaf children of a `StackAlloc` container
    /// become `StackAlloc`, and the container is recorded for dtor elision.
    #[test]
    fn test_owned_children_of_stack_container_promote_to_stack() {
        let mut prog = program_with(vec![field_store(0, 11), field_store(1, 12)], false);
        promote_owned_children_to_stack(&mut prog);
        assert_eq!(child_store_kinds(&prog), vec!["stack", "stack"]);
        assert!(
            elided_locals(&prog).contains(&LocalId::new(0)),
            "the fully-promoted container must be stamped for dtor elision"
        );
    }

    /// A field written more than once fails the atomic single-write gate: NO
    /// owned child of the container promotes, and it is NOT recorded — so
    /// `field_store`'s `libc::free` of the superseded value never hits a
    /// stack pointer.
    #[test]
    fn test_multi_write_owned_field_blocks_promotion() {
        let mut prog = program_with(
            vec![field_store(0, 11), field_store(1, 12), field_store(0, 13)],
            false,
        );
        promote_owned_children_to_stack(&mut prog);
        assert_eq!(child_store_kinds(&prog), vec!["heap", "heap", "heap"]);
        assert!(elided_locals(&prog).is_empty());
    }

    /// The single-write gate counts a compound write as a write: a field
    /// written once plainly and once through `+=` is multi-write, so no child
    /// promotes and the container is not stamped. A scan that counted only
    /// `Assign` passes this shape and hands `field_store`'s free a stack
    /// pointer.
    #[test]
    fn test_compound_rewrite_of_owned_field_blocks_promotion() {
        let mut prog = program_with(
            vec![
                field_store(0, 11),
                field_store(1, 12),
                field_compound_store(0, 13),
            ],
            false,
        );
        promote_owned_children_to_stack(&mut prog);
        assert_eq!(child_store_kinds(&prog)[..2].to_vec(), vec!["heap", "heap"]);
        assert!(elided_locals(&prog).is_empty());
    }

    /// A child whose own class carries a destructor is a non-leaf owned graph:
    /// the container fails the gate (its dtor must run), so nothing promotes.
    #[test]
    fn test_non_leaf_child_blocks_promotion() {
        let mut prog = program_with(vec![field_store(0, 11), field_store(1, 12)], true);
        promote_owned_children_to_stack(&mut prog);
        assert_eq!(child_store_kinds(&prog), vec!["heap", "heap"]);
        assert!(elided_locals(&prog).is_empty());
    }

    /// A container the stack pass left as `HeapAlloc` (it escaped) is not a
    /// frame-confined owner: its children stay heap and it is not recorded.
    #[test]
    fn test_heap_container_children_stay_heap() {
        let mut prog = program_with(vec![field_store(0, 11), field_store(1, 12)], false);
        // Flip the container init back to HeapAlloc (an escaping container).
        let HirStmtKind::VariableDecl(d) = &mut prog.functions[0].body.stmts[0].kind else {
            unreachable!("fixture inserted a VariableDecl first");
        };
        let init = d.init.as_mut().expect("fixture set an init");
        let HirExprKind::StackAlloc(a) = mem::replace(&mut init.kind, HirExprKind::Error) else {
            unreachable!("fixture built a StackAlloc container");
        };
        init.kind = HirExprKind::HeapAlloc(a);
        promote_owned_children_to_stack(&mut prog);
        assert_eq!(child_store_kinds(&prog), vec!["heap", "heap"]);
        assert!(elided_locals(&prog).is_empty());
    }
}
