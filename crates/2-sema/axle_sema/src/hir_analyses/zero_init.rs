//! Per-type "needs a pre-ctor `memset(self, 0)`" analysis.
//!
//! Stamps the program-level [`axle_hir::HirProgram::requires_zero_init`]
//! map: for every class `TypeId`, `true` when a fresh allocation must be
//! zero-filled before the ctor runs — no registered ctor, or a ctor that
//! does not provably initialise every field (`!ctor_inits_all`). Codegen's
//! `alloc/heap.rs` reads the map by `TypeId` instead of re-combining the
//! `constructors` index with `ctor_inits_all` — "sema decides, codegen
//! reads" (CONV-001).
//!
//! The fact is per-*type* (it depends only on the allocated type's ctor,
//! not the allocation site), so one map keyed by `TypeId` serves both the
//! `*Alloc` HIR nodes and the bare-`Foo(args)` constructor-call path that
//! carries no alloc node.
//!
//! Entry invariant: `ctor_init::run` has stamped `ctor_inits_all` on every
//! constructor. Exit invariant: `requires_zero_init` holds an entry for
//! every class type; codegen treats an absent key as `true` (conservative).

use std::collections::HashMap;

use axle_hir::{HirProgram, TypeId, TypeIndices};

/// Stamp `requires_zero_init` for every class type in `program`.
pub(crate) fn run(program: &mut HirProgram) {
    // Compute the type→ctor index from the same source codegen used
    // (`TypeIndices::constructors`), snapshot the per-type decision into
    // an owned map, then drop the borrow before writing it back.
    let map: HashMap<TypeId, bool> = {
        let indices = TypeIndices::compute(program);
        indices
            .class_defs
            .keys()
            .map(|&ty| (ty, needs_zero_init(program, &indices, ty)))
            .collect()
    };
    program.requires_zero_init = map;
}

/// Mirror of codegen's former `needs_zero_init`: `true` (memset required)
/// when no ctor is registered for `ty`, the ctor function is missing, or
/// the ctor does not initialise every field along the straight-line path.
fn needs_zero_init(program: &HirProgram, indices: &TypeIndices<'_>, ty: TypeId) -> bool {
    let Some(&ctor_fid) = indices.constructors.get(&ty) else {
        return true;
    };
    let Some(ctor) = program.functions.get(ctor_fid.0 as usize) else {
        return true;
    };
    !ctor.ctor_inits_all
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir::{HirFunction, HirFunctionKind, HirProgram, HirTypeDef};

    fn class(name: &str) -> HirTypeDef {
        HirTypeDef::Class {
            name: name.into(),
            base: None,
            traits: Vec::new(),
            fields: Vec::new(),
            methods: Vec::new(),
            type_params: Vec::new(),
            type_args: Vec::new(),
            template_id: None,
            span: Span::dummy(),
            facts: Default::default(),
        }
    }

    #[test]
    fn test_zero_init_no_ctor_requires_memset() {
        let mut p = HirProgram::new();
        let ty = p.push_type(class("Bare"));
        super::run(&mut p);
        assert_eq!(p.requires_zero_init.get(&ty), Some(&true));
    }

    #[test]
    fn test_zero_init_total_ctor_skips_memset() {
        let mut p = HirProgram::new();
        let ty = p.push_type(class("Full"));
        p.push_function(HirFunction {
            name: "Full::__ctor".into(),
            kind: HirFunctionKind::Constructor {
                class: ty,
                self_param: axle_hir::ParamId::new(0),
            },
            ctor_inits_all: true,
            ..Default::default()
        });
        super::run(&mut p);
        assert_eq!(p.requires_zero_init.get(&ty), Some(&false));
    }

    #[test]
    fn test_zero_init_partial_ctor_requires_memset() {
        let mut p = HirProgram::new();
        let ty = p.push_type(class("Partial"));
        p.push_function(HirFunction {
            name: "Partial::__ctor".into(),
            kind: HirFunctionKind::Constructor {
                class: ty,
                self_param: axle_hir::ParamId::new(0),
            },
            ctor_inits_all: false,
            ..Default::default()
        });
        super::run(&mut p);
        assert_eq!(p.requires_zero_init.get(&ty), Some(&true));
    }
}
