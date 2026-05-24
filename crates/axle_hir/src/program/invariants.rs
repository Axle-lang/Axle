//! Debug-only structural invariants on [`HirProgram`].
//!
//! `assert_well_formed` checks that every id vector is dense
//! (`functions[i].id.0 == i`) and that no `HirType::Error` leaks past
//! sema into the HIR codegen consumes; `validate_references` makes
//! sure every cross-id (currently just class → method `FunctionId`)
//! points at a live entry.

#![cfg(debug_assertions)]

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
        // local, field, or interface method — those would crash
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
                | HirTypeDef::Class { name, fields, .. } => {
                    for fld in fields {
                        assert_ty_no_error(&fld.ty, || {
                            format!("type `{}` (TypeId({})) field `{}`", name, tid.0, fld.name)
                        });
                    }
                }
                HirTypeDef::Interface { name, methods, .. } => {
                    for m in methods {
                        assert_ty_no_error(&m.return_type, || {
                            format!("interface `{}` method `{}` return type", name, m.name)
                        });
                        for p in &m.params {
                            assert_ty_no_error(&p.ty, || {
                                format!(
                                    "interface `{}` method `{}` param `{}`",
                                    name, m.name, p.name
                                )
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
            if let HirTypeDef::Class { methods, .. } = def {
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
    if contains_error(ty) {
        panic!(
            "HirType::Error leaked into {}; sema must have emitted a diagnostic \
             and returned before reaching `assert_well_formed`",
            label()
        );
    }
}

fn contains_error(ty: &HirType) -> bool {
    match ty {
        HirType::Error => true,
        HirType::HeapOwned(inner)
        | HirType::HeapShared(inner)
        | HirType::Borrow(inner)
        | HirType::Nullable(inner)
        | HirType::Range(inner)
        | HirType::AsyncFuture(inner)
        | HirType::Future(inner) => contains_error(inner),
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
