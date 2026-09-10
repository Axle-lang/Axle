//! Per-call-site effect stamping.
//!
//! Mirrors the facts codegen reads at a `Call` node onto the node itself
//! (`HirCallExpr.effect`), so codegen reads the field instead of an
//! external `HirNodeId`-keyed program map or re-deriving the fact. Two
//! facts are stamped:
//!
//! - `tail_position`: copied from `tail_call`'s site set (the program map
//!   stays the source of truth; this is its read-side projection).
//! - `preserves_caller_locals`: whether the call can be reasoned about as
//!   alias-free, so codegen keeps its load / heap-pointer caches across
//!   it. A non-throwing `Function` target with all-by-value-scalar args,
//!   a side-effect-free builtin, or a pure vector builtin qualifies;
//!   everything else stays `false`.
//!
//! Entry invariant: `tail_call::compute` and `may_throw::compute` have
//! run (`tail_call_sites` / `may_throw` populated). Exit invariant: every
//! `Call` carries its final `effect`.

use std::collections::HashSet;
use std::mem;

use axle_hir::builtins;
use axle_hir::visitor::{walk_hir_expr_mut, HirVisitMut};
use axle_hir::{
    FunctionId, HirCallTarget, HirExpr, HirExprKind, HirNodeId, HirProgram, TailPosition,
};

/// Stamp `effect.tail_position` and `effect.preserves_caller_locals` on
/// every call.
pub(crate) fn run(program: &mut HirProgram) {
    // Detach both read-only sets so the visitor can hold them as context
    // while mutating `program.functions` through `&mut self`.
    let sites = mem::take(&mut program.tail_call_sites);
    let may_throw = mem::take(&mut program.may_throw);
    let mut pass = CallEffectPass {
        tail_sites: &sites,
        may_throw: &may_throw,
    };
    for f in program.functions.iter_mut() {
        pass.visit_block(&mut f.body);
    }
    program.tail_call_sites = sites;
    program.may_throw = may_throw;
}

struct CallEffectPass<'a> {
    tail_sites: &'a HashSet<HirNodeId>,
    may_throw: &'a HashSet<FunctionId>,
}

impl HirVisitMut for CallEffectPass<'_> {
    fn visit_expr(&mut self, expr: &mut HirExpr) {
        let id = expr.id;
        if let HirExprKind::Call(call) = &mut expr.kind {
            if self.tail_sites.contains(&id) {
                call.effect.tail_position = TailPosition::Tail;
            }
            call.effect.preserves_caller_locals =
                preserves_caller_locals(&call.target, &call.args, self.may_throw);
        }
        walk_hir_expr_mut(self, expr);
    }
}

/// Whether the call cannot mutate caller-visible state codegen caches.
///
/// Only a non-throwing `Function` whose args are all by-value scalars is
/// alias-free (a pointer / heap / borrow / array / class arg could carry
/// an alias to a caller local the callee writes through). Builtins lower
/// to intrinsics / stdio FFI that don't touch the cached memory; vector
/// builtins are pure unless the op has a side effect (`Store`). Methods,
/// constructors, lambda and import targets are conservatively impure.
///
/// Soundness w.r.t. callee global writes: every cache this fact keeps
/// alive is keyed on a frame-local handle — `heap_ptr_cache` /
/// `heap_ptr_cache_fn` on `HeapPtrSlot::{Local, Param}`, `local_load_cache`
/// on a caller `LocalId`, `gep_value_cache` on an SSA GEP derived from one
/// of those frame bases. A callee can only clobber such memory if it holds
/// an alias to it, and the only channel for an alias is an argument; the
/// by-value-scalar gate means no pointer is handed to *this* call, so a
/// callee that merely writes a global it independently reaches cannot
/// reach the caller's cached frame storage. (A purity gate — restrict to
/// callees with `MemoryEffect::None`/`ArgMem*` — is intentionally NOT
/// added: `call_effects` runs before `purity` in `hir_analyses::run_all`,
/// so `program.purity` is empty here and reading it would silently force
/// every call to `false`, disabling the cache-keep with no safety gain.)
fn preserves_caller_locals(
    target: &HirCallTarget,
    args: &[HirExpr],
    may_throw: &HashSet<FunctionId>,
) -> bool {
    match target {
        HirCallTarget::Function(id) => {
            !may_throw.contains(id) && args.iter().all(|a| a.ty.is_by_value_scalar())
        }
        // Read the per-builtin effect off the SSOT table instead of trusting
        // the `Builtin` spelling: the `BUILTINS` table is append-only, so a
        // future builtin that writes caller memory must not be silently
        // classed as preserving it (a stale-cache miscompile).
        HirCallTarget::Builtin(id) => !builtins::builtin_writes_caller_memory(*id),
        HirCallTarget::VectorBuiltin { op, .. } => !op.has_side_effect(),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axle_diagnostics::Span;
    use axle_hir::{
        CallEffect, HirCallExpr, HirType, LocalId, MethodId, TypeId, VectorElem, VectorOp,
        VectorShape,
    };

    fn expr(ty: HirType, kind: HirExprKind) -> HirExpr {
        HirExpr::new(HirNodeId::new(0), Span::dummy(), ty, kind)
    }

    fn scalar_arg() -> HirExpr {
        expr(HirType::I64, HirExprKind::IntLiteral(1))
    }

    #[test]
    fn test_preserves_caller_locals_nonthrowing_fn_scalar_args_is_true() {
        // No pointer crosses the call boundary and the callee cannot
        // unwind → codegen may keep its load / heap-pointer caches.
        let may_throw = HashSet::new();
        assert!(preserves_caller_locals(
            &HirCallTarget::Function(FunctionId::new(1)),
            &[scalar_arg()],
            &may_throw
        ));
    }

    #[test]
    fn test_preserves_caller_locals_throwing_fn_is_false() {
        let mut may_throw = HashSet::new();
        may_throw.insert(FunctionId::new(1));
        assert!(!preserves_caller_locals(
            &HirCallTarget::Function(FunctionId::new(1)),
            &[scalar_arg()],
            &may_throw
        ));
    }

    #[test]
    fn test_preserves_caller_locals_pointer_bearing_arg_is_false() {
        // A String arg can carry an alias to a caller local the callee
        // writes through — keeping the caches alive across the call
        // would read stale values.
        let may_throw = HashSet::new();
        let arg = expr(HirType::String, HirExprKind::Local(LocalId::new(0)));
        assert!(!preserves_caller_locals(
            &HirCallTarget::Function(FunctionId::new(1)),
            &[arg],
            &may_throw
        ));
    }

    #[test]
    fn test_preserves_caller_locals_method_target_is_false() {
        // Methods are conservatively impure even with no args — the
        // receiver itself is a pointer into caller-visible state.
        let may_throw = HashSet::new();
        assert!(!preserves_caller_locals(
            &HirCallTarget::Method {
                class: TypeId::new(1),
                method: MethodId::new(0),
            },
            &[],
            &may_throw
        ));
    }

    #[test]
    fn test_preserves_caller_locals_vector_store_is_false() {
        let may_throw = HashSet::new();
        assert!(!preserves_caller_locals(
            &HirCallTarget::VectorBuiltin {
                shape: VectorShape::new(VectorElem::F32, 8),
                op: VectorOp::Store,
            },
            &[],
            &may_throw
        ));
    }

    #[test]
    fn test_preserves_caller_locals_pure_vector_builtin_is_true() {
        let may_throw = HashSet::new();
        assert!(preserves_caller_locals(
            &HirCallTarget::VectorBuiltin {
                shape: VectorShape::new(VectorElem::F32, 8),
                op: VectorOp::Splat,
            },
            &[],
            &may_throw
        ));
    }

    fn call_expr(node: u32) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(node),
            Span::dummy(),
            HirType::I64,
            HirExprKind::Call(HirCallExpr {
                target: HirCallTarget::Function(FunctionId::new(1)),
                args: vec![],
                callee_span: Span::dummy(),
                effect: CallEffect::default(),
            }),
        )
    }

    fn stamped_tail(e: &HirExpr) -> TailPosition {
        match &e.kind {
            HirExprKind::Call(c) => c.effect.tail_position,
            _ => panic!("expected Call"),
        }
    }

    #[test]
    fn test_call_effect_pass_stamps_tail_position_from_site_set() {
        let mut e = call_expr(7);
        let mut sites = HashSet::new();
        sites.insert(HirNodeId::new(7));
        let may_throw = HashSet::new();
        let mut pass = CallEffectPass {
            tail_sites: &sites,
            may_throw: &may_throw,
        };
        pass.visit_expr(&mut e);
        assert_eq!(stamped_tail(&e), TailPosition::Tail);
    }

    #[test]
    fn test_call_effect_pass_leaves_non_site_call_as_no() {
        // A call whose id is not in the tail-site set must stay `No`
        // — a spurious `tail` qualifier on a non-tail call is UB-adjacent
        // (the frame may still be live).
        let mut e = call_expr(8);
        let mut sites = HashSet::new();
        sites.insert(HirNodeId::new(7));
        let may_throw = HashSet::new();
        let mut pass = CallEffectPass {
            tail_sites: &sites,
            may_throw: &may_throw,
        };
        pass.visit_expr(&mut e);
        assert_eq!(stamped_tail(&e), TailPosition::No);
    }
}
