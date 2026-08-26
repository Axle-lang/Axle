//! Debug-only structural invariants on [`HirProgram`].
//!
//! `assert_well_formed` checks that every id vector is dense
//! (`functions[i].id.0 == i`) and that no `HirType::Error` leaks past
//! sema into the HIR codegen consumes; `validate_references` makes
//! sure every cross-id (currently just class → method `FunctionId`)
//! points at a live entry.

use super::HirProgram;
use crate::program::HirTypeDef;
use crate::ty::HirType;

impl HirProgram {
    /// Verify structural invariants in debug builds.
    ///
    /// Checks that all ID vectors are dense — i.e. `functions[i].id.0 == i`
    /// for every element. This catches off-by-one bugs in the HIR builder
    /// allocator early, before codegen emits wrong function references.
    ///
    /// Called at the end of `build_hir` (sema) and could be called at the
    /// entry of `compile_to_ir` (codegen) without runtime cost in release
    /// builds (`#[cfg(debug_assertions)]`).
    pub fn assert_well_formed(&self) {
        for (i, f) in self.functions.iter().enumerate() {
            assert_eq!(
                f.id.0 as usize, i,
                "FunctionId({}) at index {} — function IDs must be dense",
                f.id.0, i
            );
        }
        for (i, l) in self.lambdas.iter().enumerate() {
            assert_eq!(
                l.id.0 as usize, i,
                "LambdaId({}) at index {} — lambda IDs must be dense",
                l.id.0, i
            );
        }
        for (i, (type_id, _)) in self.types.iter().enumerate() {
            assert_eq!(
                type_id.0 as usize, i,
                "TypeId({}) at index {} — type IDs must be dense",
                type_id.0, i
            );
        }
        // Once sema emits any diagnostic it bails out before we get
        // here, so a clean `HirProgram` reaching this assert must
        // not carry any `HirType::Error` on a function signature,
        // local, field, or trait method — those would crash
        // codegen downstream. Catch the leak at sema time with a
        // pointer to the site instead.
        for f in &self.functions {
            assert_ty_no_error(&f.return_type, || {
                format!("function `{}` return type", f.name)
            });
            for p in &f.params {
                assert_ty_no_error(&p.ty, || {
                    format!("function `{}` param `{}`", f.name, p.name)
                });
            }
            for l in &f.locals {
                assert_ty_no_error(&l.ty, || {
                    format!("function `{}` local `{}`", f.name, l.name)
                });
            }
        }
        for (tid, def) in &self.types {
            match def {
                HirTypeDef::Struct { name, fields, .. }
                | HirTypeDef::Class { name, fields, .. }
                | HirTypeDef::Exception { name, fields, .. } => {
                    for fld in fields {
                        assert_ty_no_error(&fld.ty, || {
                            format!("type `{}` (TypeId({})) field `{}`", name, tid.0, fld.name)
                        });
                    }
                }
                HirTypeDef::Trait { name, methods, .. } => {
                    for m in methods {
                        assert_ty_no_error(&m.return_type, || {
                            format!("trait `{}` method `{}` return type", name, m.name)
                        });
                        for p in &m.params {
                            assert_ty_no_error(&p.ty, || {
                                format!("trait `{}` method `{}` param `{}`", name, m.name, p.name)
                            });
                        }
                    }
                }
                HirTypeDef::Enum { .. } | HirTypeDef::Alias { .. } => {}
            }
        }
    }

    /// Trip a `debug_assert!` if any sema analysis bit is unset by
    /// the time `assert_well_formed` runs. Caller is responsible for
    /// having called every analysis's `run` / `compute` entry point
    /// at least once on this `HirProgram` ; missing bits mean codegen
    /// would consume a default-but-conservative value (e.g. every
    /// alloc routed to `LibcMalloc`) and silently regress.
    pub fn assert_analyses_ran(&self) {
        let r = &self.analyses_run;
        assert!(r.may_throw, "analysis::may_throw did not run");
        assert!(r.tail_call, "analysis::tail_call did not run");
        assert!(r.call_effects, "analysis::call_effects did not run");
        assert!(r.purity, "analysis::purity did not run");
        assert!(r.termination, "analysis::termination did not run");
        assert!(r.cold_fn, "analysis::cold_fn did not run");
        assert!(r.arena_usage, "analysis::arena_usage did not run");
        assert!(
            r.returns_owned_string,
            "analysis::returns_owned_string did not run"
        );
        assert!(
            r.ffi_string_ownership,
            "analysis::ffi_string_ownership did not run"
        );
        assert!(r.ctor_init, "analysis::ctor_init did not run");
        assert!(r.zero_init, "analysis::zero_init did not run");
        assert!(r.loop_shape, "analysis::loop_shape did not run");
        assert!(r.alloc_routing, "analysis::alloc_routing did not run");
        assert!(r.loop_arena_scope, "analysis::loop_arena_scope did not run");
        assert!(r.loop_unroll, "analysis::loop_unroll did not run");
        assert!(r.index_signedness, "analysis::index_signedness did not run");
        assert!(r.main_signature, "analysis::main_signature did not run");
        assert!(r.tail_expr, "analysis::tail_expr did not run");
        assert!(r.param_abi_attrs, "analysis::param_abi_attrs did not run");
        assert!(r.param_ref_attrs, "analysis::param_ref_attrs did not run");
        assert!(r.load_abi_attrs, "analysis::load_abi_attrs did not run");
        assert!(r.inline_decision, "analysis::inline_decision did not run");
        assert!(r.subclass_closure, "analysis::subclass_closure did not run");
        assert!(
            r.trait_dispatch_rows,
            "analysis::trait_dispatch_rows did not run"
        );
        assert!(
            r.trait_impl_closure,
            "analysis::trait_impl_closure did not run"
        );
        assert!(r.rtti_layout, "analysis::rtti_layout did not run");
        assert!(r.template_body, "analysis::template_body did not run");
        assert!(
            r.intrinsic_lowering,
            "analysis::intrinsic_lowering did not run"
        );
        assert!(r.hash_key_usage, "analysis::hash_key_usage did not run");
        // `escape_analyse` is `PassTier::Lower`, so a false bit is never a
        // lighter configuration: `drop_insertion` reads the stamp it writes to
        // decide who owes a release, and without it neither answer is correct —
        // a leak one way, a double-free the other. The *promotion* beside it is
        // optional and leaves no bit to check.
        assert!(
            r.escape_analysis,
            "escape analysis did not run, so drop_insertion had no stamp to read — the pass is PassTier::Lower and no configuration may leave it out"
        );
        // Not "did not run" like its neighbours: `drop_insertion` is
        // unconditional, so a false bit here means a later pass *cleared* it by
        // rewriting where a binding's storage lives, and nothing redrew the
        // plan. The cleanups on this program were chosen for allocations that no
        // longer exist — a `free` on a frame address, not a missed refinement.
        assert!(
            r.drop_plan,
            "the drop plan was invalidated after drop_insertion drew it and nothing recomputed it — a pass that rewrites where a binding's storage lives must run before the plan is drawn, not after"
        );
    }

    /// Verify that every `FunctionId` referenced inside type definitions
    /// points to a valid entry in `self.functions`.
    ///
    /// Only active in debug builds; called by the HIR builder after
    /// construction to catch dangling references early.
    pub fn validate_references(&self) {
        for (type_id, def) in &self.types {
            if let HirTypeDef::Class { methods, .. } | HirTypeDef::Exception { methods, .. } = def {
                for &mid in methods {
                    assert!(
                        (mid.0 as usize) < self.functions.len(),
                        "Class TypeId({}) references FunctionId({}) which is out of range \
                         (program has {} functions)",
                        type_id.0,
                        mid.0,
                        self.functions.len()
                    );
                }
            }
        }
    }
}

/// Recursive check: `HirType::Error` must not appear anywhere in
/// the tree. Used by `assert_well_formed`.
fn assert_ty_no_error(ty: &HirType, label: impl FnOnce() -> String) {
    assert!(
        !contains_error(ty),
        "HirType::Error leaked into {}; sema must have emitted a diagnostic \
         and returned before reaching `assert_well_formed`",
        label()
    );
}

fn contains_error(ty: &HirType) -> bool {
    match ty {
        HirType::Error => true,
        HirType::HeapOwned(inner)
        | HirType::HeapShared(inner)
        | HirType::HeapWeak(inner)
        | HirType::Borrow(inner)
        | HirType::Nullable(inner)
        | HirType::Range(inner)
        | HirType::Future(inner)
        | HirType::Task(inner) => contains_error(inner),
        HirType::ArenaRef(inner, _) => contains_error(inner),
        HirType::Array { elem, .. } => contains_error(elem),
        HirType::Tuple(elems) => elems.iter().any(contains_error),
        HirType::Function(sig) => {
            sig.params.iter().any(contains_error) || contains_error(&sig.return_type)
        }
        HirType::Vec { elem, .. } => contains_error(elem),
        HirType::Ptr(Some(inner)) => contains_error(inner),
        HirType::Ptr(None) => false,
        HirType::I8
        | HirType::I16
        | HirType::I32
        | HirType::I64
        | HirType::U8
        | HirType::U16
        | HirType::U32
        | HirType::U64
        | HirType::F32
        | HirType::F64
        | HirType::Bool
        | HirType::Char
        | HirType::Unit
        | HirType::String
        | HirType::User(_)
        | HirType::TypeParam(_) => false,
    }
}
