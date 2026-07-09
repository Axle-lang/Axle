//! Value-range analysis — stamp `BoundsCheckPolicy::Elided` on every array
//! index proven within `[0, N)` of a static-length receiver.
//!
//! # Pipeline role
//!
//! A read-only analysis (runs after `index_signedness` / `div_guard`): it
//! forward-propagates a per-function abstract environment (`LocalId →
//! Interval`, over `axle_sema_kernel::interval`) through each user
//! function body and, at every `arr[idx]` site whose receiver has a
//! compile-time length `N`, elides the runtime bounds guard when the
//! index interval provably fits `[0, N)`. Codegen then drops the
//! `icmp uge idx, N → axle_panic_oob` and emits the bare `inbounds` GEP.
//!
//! # Soundness (paramount)
//!
//! A wrongly-elided check is a memory-safety hole, so the analysis is
//! conservative by construction:
//!   * The default everywhere is ⊤ (unknown): an unmodelled expression, an
//!     untracked or alias-poisoned local, or a loop that fails to converge
//!     yields ⊤, which never fits any length — the check stays `Checked`.
//!   * A local whose address is taken is poisoned (a store through the
//!     alias is invisible to this value-blind pass), mirroring `div_guard`
//!     / `index_signedness`.
//!   * The length `N` is read from the exact source codegen uses
//!     (`receiver_static_len`), so proving `idx < N` bounds the very
//!     allocation the `inbounds` GEP is built against.
//!   * Only static-length receivers are handled; a dynamic `T[]` (runtime
//!     length) is left `Checked`.
//!
//! The pass only ever writes `Elided`, never `Checked`, so it can tighten
//! a guard away but never re-introduce one — an index already proven at
//! lowering is untouched, and an un-run pass leaves every guard in place
//! (correct, just unoptimised).

mod env;
mod eval;
mod interp;

use axle_hir::visitor::{walk_hir_expr, HirVisit};
use axle_hir::{HirBlock, HirExpr, HirExprKind, HirProgram, LocalId};
use std::collections::{HashMap, HashSet};

/// Read-only per-function context: the alias-poisoned locals (always ⊤)
/// and the static element counts of `Local` buffer receivers
/// (`static_buf_count`).
pub(crate) struct RangeCtx {
    poisoned: HashSet<LocalId>,
    buf_counts: HashMap<LocalId, u64>,
}

impl RangeCtx {
    /// `true` when `id`'s address is taken somewhere in the function — a
    /// mutation channel this pass cannot follow, so the local reads as ⊤.
    fn is_poisoned(&self, id: LocalId) -> bool {
        self.poisoned.contains(&id)
    }

    /// The `static_buf_count` of a `Local` receiver (a `T[N]` /
    /// `malloc<T>(N)` const-count buffer), if any.
    fn buf_count(&self, id: LocalId) -> Option<u64> {
        self.buf_counts.get(&id).copied()
    }

    /// Test-only constructor from a raw poison set and buffer-count map.
    #[cfg(test)]
    pub(crate) fn for_test(poisoned: HashSet<LocalId>, buf_counts: HashMap<LocalId, u64>) -> Self {
        Self {
            poisoned,
            buf_counts,
        }
    }
}

/// Entry point — stamp `BoundsCheckPolicy::Elided` on every provably
/// in-bounds index across the program's user functions. Skips native /
/// async / carried-template bodies (mirrors `div_guard`): async frames are
/// rewritten before this phase, and native / carried bodies carry no
/// user-authored index loops to optimise.
pub(crate) fn run(program: &mut HirProgram) {
    for f in program.iter_user_functions_mut() {
        if f.is_async || f.carried_body {
            continue;
        }
        let buf_counts: HashMap<LocalId, u64> = f
            .locals
            .iter()
            .filter_map(|l| l.static_buf_count.map(|n| (l.id, n)))
            .collect();
        let poisoned = collect_poisoned(&f.body);
        let ctx = RangeCtx {
            poisoned,
            buf_counts,
        };
        let _ = interp::exec_block(&ctx, &mut f.body, env::Env::new(), true);
    }
}

/// The set of locals whose address is taken anywhere in `body`. A `&local`
/// opens a store channel the value-blind analysis cannot track, so the
/// local is demoted to ⊤ for the whole function.
fn collect_poisoned(body: &HirBlock) -> HashSet<LocalId> {
    let mut collector = PoisonCollector {
        poisoned: HashSet::new(),
    };
    collector.visit_block(body);
    collector.poisoned
}

struct PoisonCollector {
    poisoned: HashSet<LocalId>,
}

impl HirVisit for PoisonCollector {
    fn visit_expr(&mut self, expr: &HirExpr) {
        if let HirExprKind::AddrOf(inner) = &expr.kind {
            if let HirExprKind::Local(id) = &inner.kind {
                self.poisoned.insert(*id);
            }
        }
        walk_hir_expr(self, expr);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axle_common::Mutability;
    use axle_diagnostics::Span;
    use axle_hir::{
        ArithOp, ArraySize, BoundsCheckPolicy, HirArithBinary, HirAssignExpr, HirBlock, HirExpr,
        HirExprKind, HirForOfStmt, HirForPattern, HirFunction, HirIndexExpr, HirLoopMeta,
        HirNodeId, HirRangeBinary, HirStmt, HirStmtKind, HirType, HirVariableDecl, HirWhileStmt,
        IndexSignedness, RangeSignedness, ScalarSignedness,
    };

    fn node(ty: HirType, kind: HirExprKind) -> HirExpr {
        HirExpr::new(HirNodeId::new(0), Span::dummy(), ty, kind)
    }

    fn int_lit(n: i64) -> HirExpr {
        node(HirType::I64, HirExprKind::IntLiteral(n))
    }

    fn arr_static(n: u64) -> HirType {
        HirType::Array {
            elem: Box::new(HirType::I32),
            size: ArraySize::Static(n),
        }
    }

    /// A `receiver[idx]` read whose receiver is a static array of length `n`.
    fn index_read(n: u64, receiver_local: u32, idx: HirExpr) -> HirExpr {
        node(
            HirType::I32,
            HirExprKind::Index(HirIndexExpr {
                receiver: Box::new(node(
                    arr_static(n),
                    HirExprKind::Local(LocalId::new(receiver_local)),
                )),
                idx: Box::new(idx),
                idx_signedness: IndexSignedness::Signed,
                check: BoundsCheckPolicy::Checked,
            }),
        )
    }

    fn var_decl(local: u32, init: HirExpr) -> HirStmt {
        HirStmt::new(
            HirStmtKind::VariableDecl(HirVariableDecl {
                local: LocalId::new(local),
                name: format!("v{local}"),
                ty: HirType::I32,
                init: Some(init),
                mutability: Mutability::Mutable,
            }),
            Span::dummy(),
        )
    }

    fn arith(op: ArithOp, lhs: HirExpr, rhs: HirExpr) -> HirExpr {
        node(
            HirType::I64,
            HirExprKind::ArithBinary(HirArithBinary {
                op,
                lhs: Box::new(lhs),
                rhs: Box::new(rhs),
                unified_ty: HirType::I64,
                signedness: ScalarSignedness::Signed,
            }),
        )
    }

    fn local_read(id: u32) -> HirExpr {
        node(HirType::I64, HirExprKind::Local(LocalId::new(id)))
    }

    fn func(body: HirBlock) -> HirFunction {
        HirFunction {
            name: "f".into(),
            return_type: HirType::Unit,
            body,
            span: Span::dummy(),
            ..Default::default()
        }
    }

    /// Run the analysis on a one-function program and collect every
    /// `HirExprKind::Index` node's stamped bounds policy.
    fn run_and_collect(f: HirFunction) -> Vec<BoundsCheckPolicy> {
        let mut p = HirProgram::new();
        p.push_function(f);
        run(&mut p);
        collect_checks(&p.functions[0].body)
    }

    fn collect_checks(body: &HirBlock) -> Vec<BoundsCheckPolicy> {
        struct C(Vec<BoundsCheckPolicy>);
        impl HirVisit for C {
            fn visit_expr(&mut self, e: &HirExpr) {
                if let HirExprKind::Index(i) = &e.kind {
                    self.0.push(i.check);
                }
                walk_hir_expr(self, e);
            }
        }
        let mut c = C(Vec::new());
        c.visit_block(body);
        c.0
    }

    #[test]
    fn test_run_forof_zero_to_n_index_into_static_array_is_elided() {
        // for (i of 0..8) { let x = arr[i]; }  with arr : i32[8]
        // → i ∈ [0,7] ⊂ [0,8) → the bounds check is elided.
        let idx = local_read(0);
        let body_stmt = var_decl(2, index_read(8, 1, idx));
        let range = node(
            HirType::Range(Box::new(HirType::I64)),
            HirExprKind::RangeBinary(HirRangeBinary {
                inclusive: false,
                lo: Box::new(int_lit(0)),
                hi: Box::new(int_lit(8)),
                signedness: RangeSignedness::MixedSigned,
            }),
        );
        let for_of = HirStmt::new(
            HirStmtKind::ForOf(HirForOfStmt {
                pattern: HirForPattern::Identifier(LocalId::new(0)),
                iterable: range,
                body: HirBlock::new(vec![body_stmt], Span::dummy()),
                has_outer_continue: false,
                meta: HirLoopMeta::default(),
            }),
            Span::dummy(),
        );
        let checks = run_and_collect(func(HirBlock::new(vec![for_of], Span::dummy())));
        assert_eq!(checks, vec![BoundsCheckPolicy::Elided]);
    }

    #[test]
    fn test_run_unknown_index_stays_checked() {
        // let x = arr[p];  with an unproven index (Param) → kept Checked.
        let unknown = node(HirType::I64, HirExprKind::Param(axle_hir::ParamId::new(0)));
        let body_stmt = var_decl(2, index_read(8, 1, unknown));
        let checks = run_and_collect(func(HirBlock::new(vec![body_stmt], Span::dummy())));
        assert_eq!(checks, vec![BoundsCheckPolicy::Checked]);
    }

    #[test]
    fn test_run_lcg_modulo_index_proves_nonneg_and_elides() {
        // let seed = 12345;
        // while (true) {
        //     seed = (seed * 1103515245) % 2147483647;   // stays >= 0
        //     let x = arr[seed % 20000];                  // ∈ [0,19999]
        // }                                               // arr : i32[20000]
        // The fixpoint widens `seed` to [0, +inf); `seed % 20000` then
        // fits [0,20000). This is the master lever from the bench audit.
        let seed_decl = var_decl(0, int_lit(12345));
        let lcg = arith(
            ArithOp::Mod,
            arith(ArithOp::Mul, local_read(0), int_lit(1103515245)),
            int_lit(2147483647),
        );
        let assign = node(
            HirType::I64,
            HirExprKind::Assign(HirAssignExpr {
                target: axle_hir::HirLValue::Local(LocalId::new(0)),
                value: Box::new(lcg),
            }),
        );
        let idx = arith(ArithOp::Mod, local_read(0), int_lit(20000));
        let use_stmt = var_decl(2, index_read(20000, 1, idx));
        let while_body = HirBlock::new(
            vec![
                HirStmt::new(HirStmtKind::Expression(assign), Span::dummy()),
                use_stmt,
            ],
            Span::dummy(),
        );
        let while_stmt = HirStmt::new(
            HirStmtKind::While(HirWhileStmt {
                condition: node(HirType::Bool, HirExprKind::BoolLiteral(true)),
                body: while_body,
                meta: HirLoopMeta::default(),
            }),
            Span::dummy(),
        );
        let checks = run_and_collect(func(HirBlock::new(
            vec![seed_decl, while_stmt],
            Span::dummy(),
        )));
        assert_eq!(checks, vec![BoundsCheckPolicy::Elided]);
    }
}
