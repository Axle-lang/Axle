//! The teardown a folded child no longer owns.
//!
//! A child folded into its parent is a sub-object of the parent's storage, and
//! the parent's own teardown covers it. An arena site that still named a
//! destructor for it would register one over an interior address, so the finalizer
//! the arena pass stamped is cleared on the one node that constructs it. A
//! release statement over the child would hand the allocator that interior
//! address, so it is replaced by an empty block.
//!
//! Entry: [`HirProgram::inline_fields`] is settled. Exit: no arena allocation
//! stored into an inlined field carries a finalizer, and no `Free`,
//! `DropOwnedObject` or `DropTraitObject` — in a body or in an unwind-cleanup
//! list — names an inlined field, which is what
//! lets codegen construct the sub-object from the node as it stands and release
//! every operand it is handed as an allocation of its own.

use std::collections::{HashMap, HashSet};

use axle_hir_core::ids::TypeId;
use axle_hir_core::positions::FieldIndex;

use axle_hir::expr::{HirExpr, HirExprKind, HirLValue};
use axle_hir::program::HirProgram;
use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};
use axle_hir::visitor::{walk_hir_expr_mut, walk_hir_stmt_mut, HirVisitMut};

use axle_sema_facts::cfg::unwind;

/// Clear the finalizer of every arena allocation stored into an inlined field,
/// and drop every release statement over one.
pub(super) fn fold_teardown(program: &mut HirProgram) {
    let HirProgram {
        functions,
        inline_fields,
        ..
    } = program;
    let mut clearing = FoldedFinalizers { inline_fields };
    for function in functions.iter_mut() {
        clearing.visit_block(&mut function.body);
    }
}

struct FoldedFinalizers<'a> {
    inline_fields: &'a HashMap<TypeId, HashSet<FieldIndex>>,
}

impl FoldedFinalizers<'_> {
    fn is_inlined(&self, origin: TypeId, index: FieldIndex) -> bool {
        self.inline_fields
            .get(&origin)
            .is_some_and(|fields| fields.contains(&index))
    }

    /// Whether `operand` reads a field some class folded into its parent.
    fn reads_inlined_field(&self, operand: &HirExpr) -> bool {
        match &operand.kind {
            HirExprKind::Field(field) => self.is_inlined(field.origin, field.index),
            _ => false,
        }
    }

    /// Whether `target` names a field some class folded into its parent.
    fn is_inlined_target(&self, target: &HirLValue) -> bool {
        match target {
            HirLValue::Field { origin, index, .. } => self.is_inlined(*origin, *index),
            HirLValue::Local(_)
            | HirLValue::Param(_)
            | HirLValue::Index { .. }
            | HirLValue::Deref(_)
            | HirLValue::Error => false,
        }
    }
}

impl HirVisitMut for FoldedFinalizers<'_> {
    fn visit_stmt(&mut self, stmt: &mut HirStmt) {
        let released = stmt.kind.released_object();
        if released.is_some_and(|operand| self.reads_inlined_field(operand)) {
            stmt.kind = HirStmtKind::Block(HirBlock::new(Vec::new(), stmt.span));
            return;
        }
        if let Some(cleanups) = stmt.unwind_cleanups_mut_keeping_set() {
            for cleanup in cleanups.iter_mut() {
                self.visit_stmt(cleanup);
            }
        }
        walk_hir_stmt_mut(self, stmt);
    }

    fn visit_expr(&mut self, expr: &mut HirExpr) {
        // A raising node's unwind-cleanup list releases what a constructor wrote
        // before it raised, `drop self.f` among it. The ordinary descent does not
        // reach the list, and the edit is a function of the statement, so every
        // site of a shared set takes it.
        if let Some(cleanups) = unwind::node_unwind_cleanups_mut_keeping_set(expr) {
            for stmt in cleanups.iter_mut() {
                self.visit_stmt(stmt);
            }
        }
        walk_hir_expr_mut(self, expr);
        let HirExprKind::Assign(assign) = &mut expr.kind else {
            return;
        };
        if !self.is_inlined_target(&assign.target) {
            return;
        }
        if let HirExprKind::ArenaAlloc(arena) = &mut assign.value.kind {
            arena.set_finalizer(None);
        }
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{ArenaId, FunctionId, HirNodeId, LocalId};
    use axle_hir_core::ty::HirType;
    use axle_hir_core::verdict::{AccessBytes, CtorDisposition, HirAllocStrategy};

    use axle_hir::expr::{HirArenaAllocation, HirAssignExpr, HirFieldExpr};
    use axle_hir::program::HirFunction;
    use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};
    use axle_hir::visitor::{walk_hir_block, walk_hir_expr, walk_hir_stmt, HirVisit};

    use super::*;

    const PARENT: TypeId = TypeId::new(0);
    const CHILD: TypeId = TypeId::new(1);
    const FOLDED_FIELD: u32 = 0;
    const POINTER_FIELD: u32 = 1;
    const CHILD_DESTRUCTOR: FunctionId = FunctionId::new(9);

    /// `p.field<index> = <arena Child registering a destructor>`.
    fn store_arena_child(index: u32) -> HirStmt {
        let child = HirExpr::new(
            HirNodeId::new(1),
            Span::dummy(),
            HirType::HeapOwned(Box::new(HirType::User(CHILD))),
            HirExprKind::ArenaAlloc(HirArenaAllocation {
                ty: CHILD,
                args: Vec::new(),
                arena: ArenaId::FRAME,
                strategy: HirAllocStrategy::ArenaBump,
                unwind: Default::default(),
                finalizer: Some(CHILD_DESTRUCTOR),
                ctor_fid: None,
                ctor: CtorDisposition::Invoked,
            }),
        );
        let receiver = HirExpr::new(
            HirNodeId::new(2),
            Span::dummy(),
            HirType::HeapOwned(Box::new(HirType::User(PARENT))),
            HirExprKind::Local(LocalId::new(0)),
        );
        let assign = HirExpr::new(
            HirNodeId::new(3),
            Span::dummy(),
            HirType::Unit,
            HirExprKind::Assign(HirAssignExpr {
                target: HirLValue::Field {
                    receiver: Box::new(receiver),
                    index: FieldIndex::new(index),
                    origin: PARENT,
                    bytes: AccessBytes::default(),
                },
                value: Box::new(child),
            }),
        );
        HirStmt::new(HirStmtKind::Expression(assign), Span::dummy())
    }

    fn program_folding_field_zero() -> HirProgram {
        let mut program = HirProgram::new();
        program.push_function(HirFunction {
            name: "f".into(),
            body: HirBlock::new(
                vec![
                    store_arena_child(FOLDED_FIELD),
                    store_arena_child(POINTER_FIELD),
                ],
                Span::dummy(),
            ),
            span: Span::dummy(),
            ..Default::default()
        });
        program
            .inline_fields
            .entry(PARENT)
            .or_default()
            .insert(FieldIndex::new(FOLDED_FIELD));
        program
    }

    fn finalizer_of_store(program: &HirProgram, statement: usize) -> Option<FunctionId> {
        let HirStmtKind::Expression(expr) = &program.functions[0].body.stmts[statement].kind else {
            panic!("the fixture holds an expression statement at {statement}");
        };
        let HirExprKind::Assign(assign) = &expr.kind else {
            panic!("the statement at {statement} is an assignment");
        };
        let HirExprKind::ArenaAlloc(arena) = &assign.value.kind else {
            panic!("the stored value is an arena allocation");
        };
        arena.finalizer
    }

    /// A child folded into its parent is a sub-object: it registers nothing.
    #[test]
    fn test_folded_child_arena_site_loses_its_finalizer() {
        let mut program = program_folding_field_zero();
        fold_teardown(&mut program);
        assert_eq!(finalizer_of_store(&program, 0), None);
    }

    /// The control: a field that stays a pointer is a separate arena object and
    /// keeps the destructor it registers.
    #[test]
    fn test_unfolded_child_arena_site_keeps_its_finalizer() {
        let mut program = program_folding_field_zero();
        fold_teardown(&mut program);
        assert_eq!(finalizer_of_store(&program, 1), Some(CHILD_DESTRUCTOR));
    }

    /// `p.field<index>` read as the operand of a release.
    fn child_field(index: u32) -> HirExpr {
        let receiver = HirExpr::new(
            HirNodeId::new(5),
            Span::dummy(),
            HirType::HeapOwned(Box::new(HirType::User(PARENT))),
            HirExprKind::Local(LocalId::new(0)),
        );
        HirExpr::new(
            HirNodeId::new(6),
            Span::dummy(),
            HirType::HeapOwned(Box::new(HirType::User(CHILD))),
            HirExprKind::Field(HirFieldExpr::new(
                Box::new(receiver),
                FieldIndex::new(index),
                PARENT,
            )),
        )
    }

    fn program_releasing(index: u32) -> HirProgram {
        let releases = [
            HirStmtKind::Free(child_field(index)),
            HirStmtKind::DropOwnedObject {
                class_id: Some(CHILD),
                ptr: child_field(index),
                nullable: false,
            },
            HirStmtKind::DropTraitObject {
                trait_id: CHILD,
                ptr: child_field(index),
                nullable: false,
            },
        ];
        let mut program = HirProgram::new();
        program.push_function(HirFunction {
            name: "dtor".into(),
            body: HirBlock::new(
                releases
                    .into_iter()
                    .map(|kind| HirStmt::new(kind, Span::dummy()))
                    .collect(),
                Span::dummy(),
            ),
            span: Span::dummy(),
            ..Default::default()
        });
        program
            .inline_fields
            .entry(PARENT)
            .or_default()
            .insert(FieldIndex::new(FOLDED_FIELD));
        program
    }

    fn released_objects(program: &HirProgram) -> usize {
        program.functions[0]
            .body
            .stmts
            .iter()
            .filter(|stmt| stmt.kind.released_object().is_some())
            .count()
    }

    /// A release over a child folded into its parent would free an interior
    /// address: all three shapes are gone once the fold has run.
    #[test]
    fn test_release_of_a_folded_child_is_deleted() {
        let mut program = program_releasing(FOLDED_FIELD);
        assert_eq!(released_objects(&program), 3);
        fold_teardown(&mut program);
        assert_eq!(released_objects(&program), 0);
    }

    /// Every release statement in the program, through the front end.
    #[derive(Default)]
    struct Releases {
        operands: Vec<HirExpr>,
    }

    impl HirVisit for Releases {
        fn visit_stmt(&mut self, stmt: &HirStmt) {
            if let Some(operand) = stmt.kind.released_object() {
                self.operands.push(operand.clone());
            }
            walk_hir_stmt(self, stmt);
        }

        fn visit_expr(&mut self, expr: &HirExpr) {
            for cleanup in unwind::node_unwind_cleanups(expr).unwrap_or_default() {
                self.visit_stmt(cleanup);
            }
            walk_hir_expr(self, expr);
        }
    }

    /// The synthesised destructor of a parent that folded its children releases
    /// none of them, and the control parent that kept a pointer still releases
    /// its child.
    #[test]
    fn test_a_folded_parents_destructor_releases_no_child() {
        let src = "class Wrap {
    pub(file) value : i64;
    Wrap(v : i64) { self.value = v; }
}
class Pair {
    pub(file) a : Wrap;
    pub(file) b : Wrap;
    Pair(v : i64) { self.a = new Wrap(v); self.b = new Wrap(v); }
}
class Loose {
    pub(file) a : Wrap;
    Loose(v : i64) { self.a = new Wrap(v); }
}
fn main() : i32 {
    let p = new Pair(1);
    let l = new Loose(2);
    let kept = l.a;
    return (p.a.value + kept.value) as i32;
}
";
        let program = crate::tests::analyze_code(src).expect("the fixture compiles");
        let folded = |name: &str| {
            let class = program
                .types
                .iter()
                .find_map(|(id, def)| (def.name() == name).then_some(*id))
                .expect("the class exists");
            program.inline_fields.contains_key(&class)
        };
        assert!(folded("Pair"), "the gate folds the children of `Pair`");
        assert!(
            !folded("Loose"),
            "the gate refuses `Loose`, whose child is lent out"
        );
        let mut releases = Releases::default();
        for function in program.functions.iter() {
            walk_hir_block(&mut releases, &function.body);
        }
        assert!(
            releases
                .operands
                .iter()
                .any(|operand| matches!(operand.kind, HirExprKind::Field(_))),
            "`Loose` keeps the release of its pointer field, so the walk is not vacuous"
        );
        for operand in &releases.operands {
            if let HirExprKind::Field(field) = &operand.kind {
                assert!(
                    !program
                        .inline_fields
                        .get(&field.origin)
                        .is_some_and(|fields| fields.contains(&field.index)),
                    "a release still names an inlined field"
                );
            }
        }
    }

    /// A constructor that raises after writing a folded child releases it on the
    /// unwind edge: that release is deleted from the cleanup list too, leaving an
    /// empty block where it stood.
    #[test]
    fn test_unwind_cleanup_of_a_folded_child_is_deleted() {
        let src = r#"exception Boom extends RuntimeException {
    Boom(m : string) { super(m); }
}
class Leaf {
    pub(file) v : i32;
    Leaf(v : i32) ! Boom {
        self.v = v;
        if (v < 0) { throw Boom("negative"); }
    }
}
class Pair {
    pub(file) a : Leaf;
    pub(file) b : Leaf;
    Pair(x : i32, y : i32) ! Boom {
        self.a = new Leaf(x);
        self.b = new Leaf(y);
    }
}
@inline(never)
fn make(x : i32, y : i32) : Pair ! Boom {
    let p : Pair = new Pair(x, y);
    return p;
}
fn main() : i32 {
    try { let q = make(1, -1); return 1; } catch e : Boom { }
    return 0;
}
"#;
        let program = crate::tests::analyze_code(src).expect("the fixture compiles");
        let pair = program
            .types
            .iter()
            .find_map(|(id, def)| (def.name() == "Pair").then_some(*id))
            .expect("the class exists");
        assert!(
            program.inline_fields.contains_key(&pair),
            "the gate folds the children of `Pair`"
        );
        let mut releases = Releases::default();
        for function in program.functions.iter() {
            walk_hir_block(&mut releases, &function.body);
        }
        assert!(
            !releases.operands.is_empty(),
            "the walk reaches the program's releases, so the check below is not vacuous"
        );
        for operand in &releases.operands {
            if let HirExprKind::Field(field) = &operand.kind {
                assert!(
                    !program
                        .inline_fields
                        .get(&field.origin)
                        .is_some_and(|fields| fields.contains(&field.index)),
                    "an unwind cleanup still releases an inlined field"
                );
            }
        }
    }

    /// The control: a field that stays a pointer is a separate allocation and
    /// keeps its release.
    #[test]
    fn test_release_of_an_unfolded_child_is_kept() {
        let mut program = program_releasing(POINTER_FIELD);
        fold_teardown(&mut program);
        assert_eq!(released_objects(&program), 3);
    }
}
