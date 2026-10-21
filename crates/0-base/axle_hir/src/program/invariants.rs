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
            // A lambda that is not `async` is hoisted into a `HirFunction`, so
            // the only body left here is one sema refuses (E0700). That is
            // what lets every pass that stamps or checks per function leave
            // `lambdas` unread: a body listed here and accepted would run
            // with none of their verdicts.
            assert!(
                l.is_async,
                "LambdaId({}) is not async yet was not hoisted into a function",
                l.id.0
            );
        }
        for (i, (type_id, _)) in self.types.iter().enumerate() {
            assert_eq!(
                type_id.0 as usize, i,
                "TypeId({}) at index {} — type IDs must be dense",
                type_id.0, i
            );
        }
        // Sema bails before reaching here on any diagnostic, so a clean
        // `HirProgram` must carry no `HirType::Error` on a signature, local,
        // field or trait method — those would crash codegen downstream.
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
        | HirType::Future(inner) => contains_error(inner),
        HirType::ArenaRef(inner, _) => contains_error(inner),
        HirType::Array { elem, .. } => contains_error(elem),
        HirType::Tuple(elems) => elems.iter().any(contains_error),
        HirType::Function(sig) => {
            sig.params.iter().any(contains_error) || contains_error(&sig.return_type)
        }
        HirType::Vec { elem, .. } => contains_error(elem),
        HirType::TraitObject { args, .. } => args.iter().any(contains_error),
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

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;

    use super::*;
    use crate::{HirBlock, HirLambda, LambdaId};

    fn program_with_lambda(is_async: bool) -> HirProgram {
        let span = Span::new(0, 1);
        let mut program = HirProgram::new();
        program.push_lambda(HirLambda {
            id: LambdaId::new(0),
            params: Vec::new(),
            return_type: HirType::Unit,
            body: HirBlock::new(Vec::new(), span),
            is_async,
            span,
        });
        program
    }

    /// The one kind of lambda sema leaves listed is the async one it refuses.
    #[test]
    fn test_assert_well_formed_accepts_an_async_lambda() {
        program_with_lambda(true).assert_well_formed();
    }

    /// A non-async lambda still listed means the hoisting missed it, and the
    /// body would run with none of the per-function verdicts.
    #[test]
    #[should_panic(expected = "was not hoisted into a function")]
    fn test_assert_well_formed_refuses_a_non_async_lambda() {
        program_with_lambda(false).assert_well_formed();
    }
}
