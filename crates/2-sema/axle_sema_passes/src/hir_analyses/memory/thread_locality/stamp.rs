//! Bound the escaping seed to the codegen-visible `universe`
//! ([`collect_universe`]) and stamp the resulting per-class thread-local
//! fact onto every refcount node ([`stamp_atomicity`]). See [`super`] for
//! the algorithm overview.

use std::collections::{HashMap, HashSet};

use axle_hir_core::ids::{FunctionId, HirNodeId, TypeId};
use axle_hir_core::stamp::Reason;
use axle_hir_core::verdict::{ArrayElementCleanup, RefcountAtomicity};

use axle_hir::expr::{HirExpr, HirExprKind};
use axle_hir::program::HirProgram;
use axle_hir::stmt::{HirStmt, HirStmtKind};
use axle_hir::visitor::{
    walk_hir_expr, walk_hir_expr_mut, walk_hir_stmt, walk_hir_stmt_mut, HirVisit, HirVisitMut,
};

use axle_sema_decisions::{record, Blocker, Decision, Outcome, Subject};
use axle_sema_facts::cfg::unwind;

use crate::hir_analyses::thread_locality::{collect_shared_weak_class_ids, type_field_types};

/// The universe of classes a codegen refcount site could ever look up:
/// every `RefcountInc` / `RefcountDec` / `SharedAlloc` / `ArrayConcat`
/// (`copy_inc`) node's class, every `ArrayElementCleanup::RefcountDec` slot
/// cleanup's class (`FreeArray` /
/// `ReclaimSlot`), plus every class named by a `Shared<D>` / `Weak<D>`
/// field anywhere in the program (regardless of reachability from a
/// `spawn` seed — a class the field-graph closure never reached is, by
/// construction, not escaping, so it is `thread_local`-eligible the moment
/// a refcount site names it).
///
/// The walk also descends into a raising node's own unwind-cleanup list —
/// cloned statements `drop_insertion` stamped on the node for the synthesized
/// post-call unwind edge, not operands of the node — so a refcount site living
/// only there still enters the universe (see [`stamp_atomicity`], which must
/// cover the same list).
pub(super) fn collect_universe(program: &HirProgram) -> HashSet<TypeId> {
    let mut universe = HashSet::new();
    let mut collector = UniverseCollector {
        universe: &mut universe,
    };
    for f in &program.functions {
        collector.visit_block(&f.body);
    }
    for (_, def) in &program.types {
        for ty in type_field_types(def) {
            // Every class named by a `Shared<D>` / `Weak<D>` field, through the
            // pointer / array wrappers and the `Tuple` / `Future`
            // composites — the same descent the escape closure uses, so the
            // universe never omits a class the closure can mark escaping.
            let mut ids = Vec::new();
            collect_shared_weak_class_ids(ty, &mut ids);
            universe.extend(ids);
        }
    }
    universe
}

/// One body walk collecting every refcount-bearing node's class id.
struct UniverseCollector<'a> {
    universe: &'a mut HashSet<TypeId>,
}

impl HirVisit for UniverseCollector<'_> {
    fn visit_expr(&mut self, expr: &HirExpr) {
        match &expr.kind {
            HirExprKind::RefcountInc {
                class_id: Some(id), ..
            }
            | HirExprKind::RefcountDec {
                class_id: Some(id), ..
            } => {
                self.universe.insert(*id);
            }
            HirExprKind::SharedAlloc(alloc) => {
                self.universe.insert(alloc.ty);
            }
            HirExprKind::ArrayConcat {
                copy_inc: Some(id), ..
            } => {
                self.universe.insert(*id);
            }
            _ => {}
        }
        // A raising node's unwind-cleanup list holds cloned refcount statements
        // codegen emits verbatim on the unwind edge. They are not operands, so
        // the ordinary descent does not reach them; a class named only there
        // would drop out of the universe and could never be promoted.
        if let Some(cleanups) = unwind::node_unwind_cleanups(expr) {
            for stmt in cleanups {
                self.visit_stmt(stmt);
            }
        }
        walk_hir_expr(self, expr);
    }

    fn visit_stmt(&mut self, stmt: &HirStmt) {
        for cleanup in stmt.unwind_cleanups() {
            self.visit_stmt(cleanup);
        }
        match &stmt.kind {
            HirStmtKind::FreeArray {
                element_cleanup: ArrayElementCleanup::RefcountDec(Some(id), _),
                ..
            }
            | HirStmtKind::ReclaimSlot {
                cleanup: ArrayElementCleanup::RefcountDec(Some(id), _),
                ..
            } => {
                self.universe.insert(*id);
            }
            _ => {}
        }
        walk_hir_stmt(self, stmt);
    }
}

/// Where a refcount site is, for the journal.
///
/// The node is optional because a slot cleanup is reached through a statement
/// and a `HirStmt` carries no id; the function is then the whole site. Keeping
/// them one value is what stops a caller passing the two in the wrong order.
#[derive(Clone, Copy)]
struct Site {
    function: FunctionId,
    node: Option<HirNodeId>,
}

/// `Plain` when `class_id` names a proven thread-local class, else the
/// conservative `Atomic` default (including the `None` — no resolved
/// class — case).
///
/// `escape_causes` names, per escaping class, the seed that put it there; it is
/// read only to word the refusal and is empty when nothing is recording.
fn atomicity_for(
    class_id: Option<TypeId>,
    thread_local: &HashSet<TypeId>,
    escape_causes: &HashMap<TypeId, String>,
    site: Site,
) -> RefcountAtomicity {
    let atomicity = RefcountAtomicity::of_class(class_id, thread_local);
    let outcome = match class_id {
        Some(id) if thread_local.contains(&id) => Outcome::Applied(Reason::ProvenThreadConfined),
        // Two refusals share the atomic default. A class that does reach a
        // `spawn` is answered by the program; a class the pass could not
        // resolve is answered by the compiler — telling a reader the first when
        // it is the second misleads.
        Some(_) => Outcome::Declined(Blocker::EscapesFrame),
        None => Outcome::Declined(Blocker::OpenWorld),
    };
    record(|| Decision {
        pass: "thread_locality",
        function: Some(site.function),
        node: site.node,
        subject: Subject::RefcountAtomicity,
        outcome,
        detail: match class_id {
            Some(id) if thread_local.contains(&id) => {
                "no instance of the class reaches a spawned thread".to_owned()
            }
            Some(id) => escape_causes
                .get(&id)
                .cloned()
                .unwrap_or_else(|| "an instance can reach another thread".to_owned()),
            None => "the referent's class is not resolved at this site".to_owned(),
        },
    });
    atomicity
}

/// Stamp `atomicity` in place on every `RefcountInc` / `RefcountDec`
/// expression node, every `ArrayConcat`'s per-slot `copy_inc` increment, and
/// every `ArrayElementCleanup::RefcountDec` slot cleanup (`FreeArray` /
/// `ReclaimSlot`) — the mutating counterpart of [`collect_universe`], which
/// reads the same node shapes read-only.
///
/// Also covers a raising node's own unwind-cleanup list — codegen emits
/// these cloned statements verbatim on the synthesized post-call unwind
/// edge, so a refcount node living only there (never in a function's
/// `body`) still needs its `atomicity` stamped, or it silently keeps the
/// conservative `Atomic` default while its normal-exit twin is `Plain` —
/// two different emitted shapes for what should be one class-wide fact.
pub(super) fn stamp_atomicity(
    program: &mut HirProgram,
    thread_local: &HashSet<TypeId>,
    escape_causes: &HashMap<TypeId, String>,
) {
    for f in &mut program.functions {
        let mut stamper = AtomicityStamper {
            thread_local,
            escape_causes,
            function: f.id,
        };
        stamper.visit_block(&mut f.body);
    }
}

/// One in-place body walk applying [`atomicity_for`] to every refcount
/// node's stamped field.
struct AtomicityStamper<'a> {
    thread_local: &'a HashSet<TypeId>,
    /// Why each escaping class escapes, for the journal line of a refusal.
    escape_causes: &'a HashMap<TypeId, String>,
    /// The function being walked — the site a record names when the node it was
    /// reached through has no id of its own.
    function: FunctionId,
}

impl HirVisitMut for AtomicityStamper<'_> {
    fn visit_expr(&mut self, expr: &mut HirExpr) {
        let site = Site {
            function: self.function,
            node: Some(expr.id),
        };
        match &mut expr.kind {
            HirExprKind::RefcountInc {
                class_id,
                atomicity,
                ..
            }
            | HirExprKind::RefcountDec {
                class_id,
                atomicity,
                ..
            } => {
                *atomicity = atomicity_for(*class_id, self.thread_local, self.escape_causes, site);
            }
            // The per-slot co-owning inc of a `Shared<U>` concat element —
            // `copy_inc` is the same resolved class `atomicity_for` reads.
            HirExprKind::ArrayConcat {
                copy_inc,
                atomicity,
                ..
            } => {
                *atomicity = atomicity_for(*copy_inc, self.thread_local, self.escape_causes, site);
            }
            _ => {}
        }
        // A raising node's unwind-cleanup list holds cloned refcount statements
        // codegen emits verbatim on the unwind edge. The ordinary descent does not
        // reach them, so without this they keep the `Atomic` default while their
        // normal-exit twins are `Plain`.
        if let Some(cleanups) = unwind::node_unwind_cleanups_mut_keeping_set(expr) {
            for stmt in cleanups.iter_mut() {
                self.visit_stmt(stmt);
            }
        }
        walk_hir_expr_mut(self, expr);
    }

    fn visit_stmt(&mut self, stmt: &mut HirStmt) {
        if let Some(cleanups) = stmt.unwind_cleanups_mut_keeping_set() {
            for cleanup in cleanups.iter_mut() {
                self.visit_stmt(cleanup);
            }
        }
        match &mut stmt.kind {
            HirStmtKind::FreeArray {
                element_cleanup: ArrayElementCleanup::RefcountDec(class, atomicity),
                ..
            }
            | HirStmtKind::ReclaimSlot {
                cleanup: ArrayElementCleanup::RefcountDec(class, atomicity),
                ..
            } => {
                *atomicity = atomicity_for(
                    *class,
                    self.thread_local,
                    self.escape_causes,
                    Site {
                        function: self.function,
                        node: None,
                    },
                );
            }
            _ => {}
        }
        walk_hir_stmt_mut(self, stmt);
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{FunctionId, HirNodeId};
    use axle_hir_core::naming::Visibility;
    use axle_hir_core::ty::{ArraySize, HirType};
    use axle_hir_core::verdict::HirAllocStrategy;

    use axle_hir::expr::{HirArraySegment, HirAwait};
    use axle_hir::program::HirTypeDef;
    use axle_hir::stmt::HirBlock;

    use super::*;

    fn sp() -> Span {
        Span::new(0, 1)
    }

    /// `[ ...x ]` over a `Shared<Node>` element: one `ArrayConcat` whose
    /// `copy_inc` names `node`. `seed` is the (possibly wrong) atomicity the
    /// node is built with, so a test can prove the stamper *writes* rather
    /// than passively leaving the `Atomic` default in place.
    fn concat_expr(id: u32, node: TypeId, seed: RefcountAtomicity) -> HirExpr {
        let elem = HirType::HeapShared(Box::new(HirType::User(node)));
        HirExpr::new(
            HirNodeId::new(id),
            sp(),
            HirType::Array {
                elem: Box::new(elem.clone()),
                size: ArraySize::Dynamic,
            },
            HirExprKind::ArrayConcat {
                segments: vec![HirArraySegment::One(HirExpr::new(
                    HirNodeId::new(id + 1),
                    sp(),
                    elem,
                    HirExprKind::NullLiteral,
                ))],
                strategy: HirAllocStrategy::default(),
                copy_inc: Some(node),
                atomicity: seed,
            },
        )
    }

    /// A one-class program whose `main` body is a single `ArrayConcat`.
    fn program_with_concat(seed: RefcountAtomicity) -> (HirProgram, TypeId) {
        let mut p = HirProgram::new();
        let node = p.push_type(HirTypeDef::Class {
            name: "Node".into(),
            base: None,
            traits: Vec::new(),
            fields: Vec::new(),
            methods: Vec::new(),
            type_params: Vec::new(),
            type_args: Vec::new(),
            template_id: None,
            span: sp(),
            facts: Default::default(),
        });
        p.push_function(axle_hir::program::HirFunction {
            id: FunctionId::new(0),
            name: "main".into(),
            body: HirBlock::new(
                vec![HirStmt::new(
                    HirStmtKind::Expression(concat_expr(0, node, seed)),
                    sp(),
                )],
                sp(),
            ),
            span: sp(),
            ..Default::default()
        });
        (p, node)
    }

    /// Read back the stamped atomicity of `main`'s single `ArrayConcat`.
    fn concat_atomicity(p: &HirProgram) -> RefcountAtomicity {
        let HirStmtKind::Expression(e) = &p.functions[0].body.stmts[0].kind else {
            panic!("expected an Expression statement");
        };
        let HirExprKind::ArrayConcat { atomicity, .. } = &e.kind else {
            panic!("expected an ArrayConcat expression");
        };
        *atomicity
    }

    fn dec_expr(id: u32, node: TypeId) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(id),
            sp(),
            HirType::HeapShared(Box::new(HirType::User(node))),
            HirExprKind::RefcountDec {
                nullability: Default::default(),
                class_id: Some(node),
                atomicity: RefcountAtomicity::default(),
                last_drop: Default::default(),
                inner: Box::new(HirExpr::new(
                    HirNodeId::new(id + 1),
                    sp(),
                    HirType::HeapShared(Box::new(HirType::User(node))),
                    HirExprKind::NullLiteral,
                )),
            },
        )
    }

    /// `drop_insertion` stamps a raising node's unwind edge with cloned
    /// cleanup statements — a `RefcountDec` living *only* in that edge (never
    /// in the body's statement list) must still be reached and stamped, or
    /// codegen would emit a mismatched atomic decrement on the unwind path
    /// while the normal-exit twin decrements the same class non-atomically.
    #[test]
    fn test_stamp_atomicity_reaches_a_node_unwind_cleanup() {
        let mut p = HirProgram::new();
        let node = p.push_type(HirTypeDef::Class {
            name: "Node".into(),
            base: None,
            traits: Vec::new(),
            fields: Vec::new(),
            methods: Vec::new(),
            type_params: Vec::new(),
            type_args: Vec::new(),
            template_id: None,
            span: sp(),
            facts: Default::default(),
        });

        let mut awaited = HirExpr::new(
            HirNodeId::new(100),
            sp(),
            HirType::I32,
            HirExprKind::Await(HirAwait {
                future: Box::new(HirExpr::new(
                    HirNodeId::new(101),
                    sp(),
                    HirType::Future(Box::new(HirType::I32)),
                    HirExprKind::NullLiteral,
                )),
                unwind: Default::default(),
            }),
        );
        unwind::set_node_unwind_cleanups(
            &mut awaited,
            &[HirStmt::new(
                HirStmtKind::Expression(dec_expr(0, node)),
                sp(),
            )],
            axle_hir_core::ids::CleanupSetId::UNSHAREABLE,
        );
        p.push_function(axle_hir::program::HirFunction {
            id: FunctionId::new(0),
            name: "main".into(),
            body: HirBlock::new(
                vec![HirStmt::new(HirStmtKind::Expression(awaited), sp())],
                sp(),
            ),
            span: sp(),
            ..Default::default()
        });

        let mut thread_local = HashSet::new();
        thread_local.insert(node);
        stamp_atomicity(&mut p, &thread_local, &HashMap::new());

        let HirStmtKind::Expression(awaited) = &p.functions[0].body.stmts[0].kind else {
            panic!("expected an Expression statement");
        };
        let cleanups =
            unwind::node_unwind_cleanups(awaited).expect("the edge keeps its cleanup list");
        let HirStmtKind::Expression(e) = &cleanups[0].kind else {
            panic!("expected an Expression statement");
        };
        let HirExprKind::RefcountDec { atomicity, .. } = &e.kind else {
            panic!("expected a RefcountDec expression");
        };
        assert_eq!(*atomicity, RefcountAtomicity::Plain);
    }

    /// Any site: `atomicity_for` reaches a verdict from the class and the set
    /// alone, so the tests below vary only those two.
    fn site() -> Site {
        Site {
            function: FunctionId::new(0),
            node: None,
        }
    }

    /// A refusal names the function and the refcount node it was reached at.
    ///
    /// The pass files one verdict per refcount site, and every one of them used
    /// to arrive with no site at all: a reader told "this one stayed atomic"
    /// and never which of the program's refcounts it meant. The class is not a
    /// usable site either — it is what the verdict is *about*, and the same
    /// class is answered once per site.
    #[test]
    fn test_stamp_atomicity_record_names_the_function_and_the_node() {
        let mut p = HirProgram::new();
        let node = p.push_type(HirTypeDef::Class {
            name: "Node".into(),
            base: None,
            traits: Vec::new(),
            fields: Vec::new(),
            methods: Vec::new(),
            type_params: Vec::new(),
            type_args: Vec::new(),
            template_id: None,
            span: sp(),
            facts: Default::default(),
        });
        let fid = p.push_function(axle_hir::program::HirFunction {
            id: FunctionId::new(0),
            name: "main".into(),
            body: HirBlock::new(
                vec![HirStmt::new(
                    HirStmtKind::Expression(dec_expr(7, node)),
                    sp(),
                )],
                sp(),
            ),
            span: sp(),
            ..Default::default()
        });

        let r = axle_sema_decisions::recorder().expect("a fresh thread is not recording");
        stamp_atomicity(&mut p, &HashSet::new(), &HashMap::new());
        let log: Vec<_> = r.take();
        let recorded = log
            .iter()
            .find(|d| d.subject == Subject::RefcountAtomicity)
            .expect("the pass files one verdict per refcount site");
        assert_eq!(recorded.function, Some(fid));
        assert_eq!(recorded.node, Some(HirNodeId::new(7)));
    }

    /// A proven thread-local class drops the atomic traffic.
    #[test]
    fn test_atomicity_for_thread_local_class_is_plain() {
        let node = TypeId::new(3);
        assert_eq!(
            atomicity_for(Some(node), &HashSet::from([node]), &HashMap::new(), site()),
            RefcountAtomicity::Plain
        );
    }

    /// A class absent from the thread-local set escapes (or was never proven
    /// not to), so it keeps the atomic path.
    #[test]
    fn test_atomicity_for_escaping_class_is_atomic() {
        assert_eq!(
            atomicity_for(
                Some(TypeId::new(3)),
                &HashSet::new(),
                &HashMap::new(),
                site()
            ),
            RefcountAtomicity::Atomic
        );
    }

    /// The `None` frontier — a refcount node whose class sema could not
    /// resolve. It names no class, so no proof applies to it and it MUST fall
    /// to `Atomic`. Reading `None` as "not in the escaping set ⇒ promote"
    /// would emit a non-atomic decrement on a value that may be shared across
    /// threads: a torn count, a double free.
    #[test]
    fn test_atomicity_for_unresolved_class_id_is_atomic() {
        // Even with a non-empty thread-local set, `None` resolves to nothing.
        assert_eq!(
            atomicity_for(
                None,
                &HashSet::from([TypeId::new(0), TypeId::new(3)]),
                &HashMap::new(),
                site()
            ),
            RefcountAtomicity::Atomic
        );
    }

    /// A different class being thread-local says nothing about this one — the
    /// lookup is per-class, not "the set is non-empty".
    #[test]
    fn test_atomicity_for_other_class_thread_local_stays_atomic() {
        assert_eq!(
            atomicity_for(
                Some(TypeId::new(1)),
                &HashSet::from([TypeId::new(0)]),
                &HashMap::new(),
                site()
            ),
            RefcountAtomicity::Atomic
        );
    }

    /// A `RefcountDec` whose `class_id` is `None`, seeded with the WRONG
    /// `Plain`: the stamper must reach it and write the conservative `Atomic`
    /// back. Proves the `None` rule survives the walk, not just the helper.
    #[test]
    fn test_stamp_atomicity_unresolved_refcount_node_is_forced_atomic() {
        let mut p = HirProgram::new();
        let node = p.push_type(HirTypeDef::Class {
            name: "Node".into(),
            base: None,
            traits: Vec::new(),
            fields: Vec::new(),
            methods: Vec::new(),
            type_params: Vec::new(),
            type_args: Vec::new(),
            template_id: None,
            span: sp(),
            facts: Default::default(),
        });
        let mut dec = dec_expr(0, node);
        let HirExprKind::RefcountDec {
            class_id,
            atomicity,
            ..
        } = &mut dec.kind
        else {
            panic!("expected a RefcountDec expression");
        };
        *class_id = None;
        *atomicity = RefcountAtomicity::Plain;
        p.push_function(axle_hir::program::HirFunction {
            id: FunctionId::new(0),
            name: "main".into(),
            body: HirBlock::new(vec![HirStmt::new(HirStmtKind::Expression(dec), sp())], sp()),
            span: sp(),
            ..Default::default()
        });

        stamp_atomicity(&mut p, &HashSet::from([node]), &HashMap::new());

        let HirStmtKind::Expression(e) = &p.functions[0].body.stmts[0].kind else {
            panic!("expected an Expression statement");
        };
        let HirExprKind::RefcountDec { atomicity, .. } = &e.kind else {
            panic!("expected a RefcountDec expression");
        };
        assert_eq!(*atomicity, RefcountAtomicity::Atomic);
    }

    /// A `RefcountDec` on a thread-local class gets the plain shape — the
    /// positive direction through the walk, seeded with the wrong `Atomic` so
    /// the assertion cannot pass on a default.
    #[test]
    fn test_stamp_atomicity_refcount_dec_thread_local_class_is_plain() {
        let mut p = HirProgram::new();
        let node = p.push_type(HirTypeDef::Class {
            name: "Node".into(),
            base: None,
            traits: Vec::new(),
            fields: Vec::new(),
            methods: Vec::new(),
            type_params: Vec::new(),
            type_args: Vec::new(),
            template_id: None,
            span: sp(),
            facts: Default::default(),
        });
        let mut dec = dec_expr(0, node);
        let HirExprKind::RefcountDec { atomicity, .. } = &mut dec.kind else {
            panic!("expected a RefcountDec expression");
        };
        *atomicity = RefcountAtomicity::Atomic;
        p.push_function(axle_hir::program::HirFunction {
            id: FunctionId::new(0),
            name: "main".into(),
            body: HirBlock::new(vec![HirStmt::new(HirStmtKind::Expression(dec), sp())], sp()),
            span: sp(),
            ..Default::default()
        });

        stamp_atomicity(&mut p, &HashSet::from([node]), &HashMap::new());

        let HirStmtKind::Expression(e) = &p.functions[0].body.stmts[0].kind else {
            panic!("expected an Expression statement");
        };
        let HirExprKind::RefcountDec { atomicity, .. } = &e.kind else {
            panic!("expected a RefcountDec expression");
        };
        assert_eq!(*atomicity, RefcountAtomicity::Plain);
    }

    /// A `SharedAlloc` is a refcount site codegen looks up, so its class must
    /// enter the universe even when no explicit inc/dec node names it —
    /// otherwise the class could never be promoted.
    #[test]
    fn test_collect_universe_includes_shared_alloc_class() {
        let mut p = HirProgram::new();
        let node = p.push_type(HirTypeDef::Class {
            name: "Node".into(),
            base: None,
            traits: Vec::new(),
            fields: Vec::new(),
            methods: Vec::new(),
            type_params: Vec::new(),
            type_args: Vec::new(),
            template_id: None,
            span: sp(),
            facts: Default::default(),
        });
        let alloc = HirExpr::new(
            HirNodeId::new(0),
            sp(),
            HirType::HeapShared(Box::new(HirType::User(node))),
            HirExprKind::SharedAlloc(axle_hir::expr::HirAllocation {
                escape: Default::default(),
                ctor: Default::default(),
                ctor_fid: None,
                ty: node,
                args: Vec::new(),
                strategy: HirAllocStrategy::default(),
                unwind: Default::default(),
            }),
        );
        p.push_function(axle_hir::program::HirFunction {
            id: FunctionId::new(0),
            name: "main".into(),
            body: HirBlock::new(
                vec![HirStmt::new(HirStmtKind::Expression(alloc), sp())],
                sp(),
            ),
            span: sp(),
            ..Default::default()
        });

        assert!(collect_universe(&p).contains(&node));
    }

    /// A class named only by a `Shared<D>` FIELD — with no refcount node
    /// anywhere — is still in the universe: codegen resolves atomicity from the
    /// value's class at the node-less sites (a closure capture, an env drop,
    /// `try_unwrap`).
    #[test]
    fn test_collect_universe_includes_shared_field_class() {
        let mut p = HirProgram::new();
        let node = p.push_type(HirTypeDef::Class {
            name: "Node".into(),
            base: None,
            traits: Vec::new(),
            fields: Vec::new(),
            methods: Vec::new(),
            type_params: Vec::new(),
            type_args: Vec::new(),
            template_id: None,
            span: sp(),
            facts: Default::default(),
        });
        p.push_type(HirTypeDef::Class {
            name: "Holder".into(),
            base: None,
            traits: Vec::new(),
            fields: vec![axle_hir::program::HirField {
                name: "child".into(),
                ty: HirType::HeapShared(Box::new(HirType::User(node))),
                span: sp(),
                visibility: Visibility::Public,
            }],
            methods: Vec::new(),
            type_params: Vec::new(),
            type_args: Vec::new(),
            template_id: None,
            span: sp(),
            facts: Default::default(),
        });

        assert!(collect_universe(&p).contains(&node));
    }

    /// The universe's excluding direction: a plain (non-`Shared`) field names
    /// no refcount site, so its class stays out. Without this the universe
    /// would degenerate into "every class", and the `difference` that defines
    /// `thread_local` would stamp classes codegen never looks up.
    #[test]
    fn test_collect_universe_excludes_plain_field_class() {
        let mut p = HirProgram::new();
        let node = p.push_type(HirTypeDef::Class {
            name: "Node".into(),
            base: None,
            traits: Vec::new(),
            fields: Vec::new(),
            methods: Vec::new(),
            type_params: Vec::new(),
            type_args: Vec::new(),
            template_id: None,
            span: sp(),
            facts: Default::default(),
        });
        p.push_type(HirTypeDef::Class {
            name: "Holder".into(),
            base: None,
            traits: Vec::new(),
            fields: vec![axle_hir::program::HirField {
                name: "child".into(),
                // Owned, not Shared — no refcount traffic.
                ty: HirType::HeapOwned(Box::new(HirType::User(node))),
                span: sp(),
                visibility: Visibility::Public,
            }],
            methods: Vec::new(),
            type_params: Vec::new(),
            type_args: Vec::new(),
            template_id: None,
            span: sp(),
            facts: Default::default(),
        });

        assert!(!collect_universe(&p).contains(&node));
    }

    /// A `Weak<D>` field reaches `D` through the same
    /// `collect_shared_weak_class_ids` descent the `Shared<D>` field does — a
    /// weak count is refcount traffic too.
    #[test]
    fn test_collect_universe_includes_weak_field_class() {
        let mut p = HirProgram::new();
        let node = p.push_type(HirTypeDef::Class {
            name: "Node".into(),
            base: None,
            traits: Vec::new(),
            fields: Vec::new(),
            methods: Vec::new(),
            type_params: Vec::new(),
            type_args: Vec::new(),
            template_id: None,
            span: sp(),
            facts: Default::default(),
        });
        p.push_type(HirTypeDef::Class {
            name: "Holder".into(),
            base: None,
            traits: Vec::new(),
            fields: vec![axle_hir::program::HirField {
                name: "parent".into(),
                ty: HirType::HeapWeak(Box::new(HirType::User(node))),
                span: sp(),
                visibility: Visibility::Public,
            }],
            methods: Vec::new(),
            type_params: Vec::new(),
            type_args: Vec::new(),
            template_id: None,
            span: sp(),
            facts: Default::default(),
        });

        assert!(collect_universe(&p).contains(&node));
    }

    /// An `ArrayConcat`'s per-slot `copy_inc` increment carries the same
    /// class-wide fact as the `RefcountDec` that balances it at teardown: a
    /// proven thread-local element class must emit the plain increment, or
    /// the co-owning inc and the `FreeArray` dec disagree on shape for one
    /// class.
    #[test]
    fn test_stamp_atomicity_array_concat_thread_local_class_is_plain() {
        let (mut p, node) = program_with_concat(RefcountAtomicity::default());

        let thread_local = HashSet::from([node]);
        stamp_atomicity(&mut p, &thread_local, &HashMap::new());

        assert_eq!(concat_atomicity(&p), RefcountAtomicity::Plain);
    }

    /// The conservative direction: a class that escapes to a `spawn` is not
    /// in `thread_local`, so the concat's increment must be `Atomic`. Seeded
    /// with the *wrong* `Plain` so the assertion proves the stamper reached
    /// the node and overwrote it, rather than passing on the `Atomic` default.
    #[test]
    fn test_stamp_atomicity_array_concat_escaping_class_is_atomic() {
        let (mut p, _node) = program_with_concat(RefcountAtomicity::Plain);

        stamp_atomicity(&mut p, &HashSet::new(), &HashMap::new());

        assert_eq!(concat_atomicity(&p), RefcountAtomicity::Atomic);
    }

    /// A `Shared<Node>` element class named *only* by a concat's `copy_inc`
    /// is still a class a codegen refcount site looks up, so it must enter
    /// the universe — otherwise it could never be seeded thread-local and the
    /// concat would be pinned to the conservative atomic shape.
    #[test]
    fn test_collect_universe_includes_array_concat_copy_inc_class() {
        let (p, node) = program_with_concat(RefcountAtomicity::default());

        assert!(collect_universe(&p).contains(&node));
    }
}
