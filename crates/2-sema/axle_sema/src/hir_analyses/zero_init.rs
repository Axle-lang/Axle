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

use axle_hir::decision::{record, Blocker, Decision, Outcome, Subject};
use axle_hir::Reason;
use axle_hir::{HirProgram, TypeId, TypeIndices, ZeroInitPolicy};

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
    stamp_policies(program, &map);
    program.requires_zero_init = map;
}

/// Carry the verdict onto each class definition.
///
/// The map's **absent key** meant `true` — emit the memset — so a class the
/// index never reached keeps [`ZeroInitPolicy::Required`], which emits it too.
/// A `false` becomes [`ZeroInitPolicy::CtorInitialisesEveryField`]: the only
/// reason this analysis answers `false` is a constructor that writes every field
/// on its straight-line path. [`ZeroInitPolicy::NoFields`] is a different
/// proof — no field to zero — that nothing here establishes, so it is never
/// written; claiming it for a class with fields would leave them uninitialised.
fn stamp_policies(program: &mut HirProgram, map: &HashMap<TypeId, bool>) {
    for (id, def) in program.types.iter_mut() {
        if let Some(facts) = def.class_facts_mut() {
            facts.zero_init = match map.get(id) {
                Some(false) => ZeroInitPolicy::CtorInitialisesEveryField,
                Some(true) | None => ZeroInitPolicy::Required,
            };
        }
    }
}

/// Mirror of codegen's former `needs_zero_init`: `true` (memset required)
/// when no ctor is registered for `ty`, the ctor function is missing, or
/// the ctor does not initialise every field along the straight-line path.
fn needs_zero_init(program: &HirProgram, indices: &TypeIndices<'_>, ty: TypeId) -> bool {
    // A surviving memset is a per-allocation cost with no diagnostic, and all
    // three ways of earning one leave the same `true` behind. Which one it was
    // decides what a reader does about it: write a constructor, or finish the
    // one that already exists.
    let (needed, outcome, detail) = match indices
        .constructors
        .get(&ty)
        .and_then(|fid| program.functions.get(fid.0 as usize))
    {
        None => (
            true,
            Outcome::Declined(Blocker::BodyNotAnalysable),
            "the class has no constructor body to inspect",
        ),
        Some(ctor) if ctor.ctor_inits_all => (
            false,
            Outcome::Applied(Reason::ProvenBoundIsInert),
            "the constructor writes every field before anything reads one",
        ),
        Some(_) => (
            true,
            Outcome::Declined(Blocker::ObligationNeverPosed),
            "the constructor leaves at least one field unwritten",
        ),
    };
    record(move || Decision {
        pass: "zero_init",
        function: None,
        node: None,
        subject: Subject::ZeroInit,
        outcome,
        detail: detail.to_string(),
    });
    needed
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

    /// The stamped policy must emit the memset exactly when the map says
    /// `true` — and, for the absent key, exactly what absence meant (`true`).
    /// An inverted report would allocate an unzeroed instance whose teardown
    /// then walks garbage pointers.
    #[test]
    fn test_zero_init_stamped_policy_equals_the_map_entry() {
        let mut p = HirProgram::new();
        let bare = p.push_type(class("Bare"));
        let full = p.push_type(class("Full"));
        p.push_function(HirFunction {
            name: "Full::__ctor".into(),
            kind: HirFunctionKind::Constructor {
                class: full,
                self_param: axle_hir::ParamId::new(0),
            },
            ctor_inits_all: true,
            ..Default::default()
        });
        super::run(&mut p);
        for (id, def) in &p.types {
            let Some(facts) = def.class_facts() else {
                continue;
            };
            let map_says = p.requires_zero_init.get(id).copied().unwrap_or(true);
            assert_eq!(
                facts.zero_init.emits_memset(),
                map_says,
                "class {id:?}: the field and the map must agree"
            );
        }
        assert!(p
            .type_def(bare)
            .class_facts()
            .is_some_and(|f| f.zero_init.emits_memset()));
        assert!(p
            .type_def(full)
            .class_facts()
            .is_some_and(|f| !f.zero_init.emits_memset()));
    }

    /// A class the analysis never reached keeps the default, which emits the
    /// memset — the same answer an absent map key gave.
    #[test]
    fn test_zero_init_unanalysed_class_keeps_the_memset() {
        let mut p = HirProgram::new();
        let ty = p.push_type(class("Never"));
        assert!(!p.requires_zero_init.contains_key(&ty));
        assert!(p
            .type_def(ty)
            .class_facts()
            .is_some_and(|f| f.zero_init.emits_memset()));
    }
}
