//! Per-type "needs a pre-ctor `memset(self, 0)`" analysis.
//!
//! Stamps the program-level [`axle_hir::program::HirProgram::requires_zero_init`]
//! map: for every aggregate `TypeId`, `true` when a fresh allocation must be
//! zero-filled before the ctor runs — no registered ctor, or a ctor that
//! does not provably initialise every field (`!ctor_inits_all`). Codegen's
//! `read/class/policy.rs` reads the map by `TypeId` instead of re-combining the
//! `constructors` index with `ctor_inits_all` — "sema decides, codegen
//! reads" (CONV-001).
//!
//! The domain is every definition the index holds, not the classes that carry
//! [`axle_hir::program::ClassFacts`]: a struct and an exception are allocated through
//! the same pipeline and are zeroed or not by the same rule, so the fact has
//! no per-class home it could live in.
//!
//! The fact is per-*type* (it depends only on the allocated type's ctor,
//! not the allocation site), so one map keyed by `TypeId` serves both the
//! `*Alloc` HIR nodes and the bare-`Foo(args)` constructor-call path that
//! carries no alloc node.
//!
//! Entry invariant: `ctor_init::run` has stamped `ctor_inits_all` on every
//! constructor. Exit invariant: `requires_zero_init` holds an entry for
//! every indexed type; codegen treats an absent key as `true` (conservative).

use std::collections::HashMap;

use axle_hir_core::ids::TypeId;
use axle_hir_core::stamp::Reason;

use axle_hir::pretty;
use axle_hir::program::HirProgram;
use axle_hir::query::indices::TypeIndices;

use axle_sema_decisions::{record, Blocker, Decision, Outcome, Subject};

/// Stamp `requires_zero_init` for every class type in `program`.
pub(crate) fn run(program: &mut HirProgram) {
    // Compute the type→ctor index from the same source codegen used
    // (`TypeIndices::constructors`), snapshot the per-type decision into
    // an owned map, then drop the borrow before writing it back.
    let map: HashMap<TypeId, bool> = {
        let indices = TypeIndices::compute(program);
        indices
            .type_ids()
            .map(|ty| (ty, needs_zero_init(program, &indices, ty)))
            .collect()
    };
    program.set_requires_zero_init(map);
}

/// Mirror of codegen's former `needs_zero_init`: `true` (memset required)
/// when no ctor is registered for `ty`, a ctor function is missing, or **any**
/// ctor leaves a field unwritten along its straight-line path.
///
/// Every constructor can run at some site, so the zero-init decision must hold
/// against all of them: a memset elided because one ctor writes every field
/// would leave a field of an object built by another ctor holding whatever the
/// allocator handed over.
fn needs_zero_init(program: &HirProgram, indices: &TypeIndices<'_>, ty: TypeId) -> bool {
    // A surviving memset is a per-allocation cost with no diagnostic, and every
    // way of earning one leaves the same `true` behind. Which one it was decides
    // what a reader does about it: write a constructor, or finish the one that
    // already exists.
    //
    // The fact is per-*type* and carries no node or function, so the type's own
    // name is the only site this record can offer — without it the line names
    // the verdict and not the class it was reached for.
    let named = pretty::type_name(&program.types, ty).unwrap_or("<unnamed class>");
    let ctors = indices.constructors_of(ty);
    let (needed, outcome, detail) = if ctors.is_empty() {
        (
            true,
            Outcome::Declined(Blocker::ClassHasNoConstructor),
            format!("{named}: the class declares no constructor"),
        )
    } else if ctors.iter().all(|fid| {
        program
            .functions
            .get(fid.0 as usize)
            .is_some_and(|c| c.ctor_inits_all)
    }) {
        (
            false,
            Outcome::Applied(Reason::ProvenBoundIsInert),
            format!("{named}: every constructor writes every field before anything reads one"),
        )
    } else {
        (
            true,
            Outcome::Declined(Blocker::ConstructorLeavesAFieldUnwritten),
            format!("{named}: a constructor returns with a field it never wrote"),
        )
    };
    record(move || Decision {
        pass: "zero_init",
        function: None,
        node: None,
        subject: Subject::ZeroInit,
        outcome,
        detail,
    });
    needed
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::ParamId;
    use axle_hir_core::verdict::HirFunctionKind;

    use axle_hir::program::{HirFunction, HirProgram, HirTypeDef};

    use axle_sema_decisions::{recorder, Blocker, Decision, Outcome};

    /// Run the pass with a recorder live and hand back what it filed.
    fn journal(program: &mut HirProgram) -> Vec<Decision> {
        let r = recorder().expect("a fresh thread is not recording");
        super::run(program);
        r.take()
    }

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
                self_param: ParamId::new(0),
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
                self_param: ParamId::new(0),
            },
            ctor_inits_all: false,
            ..Default::default()
        });
        super::run(&mut p);
        assert_eq!(p.requires_zero_init.get(&ty), Some(&true));
    }

    /// The journal lists classes in id order however the index hashes them, so
    /// two compilations of one program file identical lines.
    #[test]
    fn test_zero_init_journal_follows_type_id_order() {
        let mut p = HirProgram::new();
        let names: Vec<String> = (0..32).map(|i| format!("Bare{i}")).collect();
        for name in &names {
            p.push_type(class(name));
        }
        let log = journal(&mut p);
        let filed: Vec<&str> = log
            .iter()
            .map(|d| d.detail.split(':').next().unwrap_or_default())
            .collect();
        let expected: Vec<&str> = names.iter().map(String::as_str).collect();
        assert_eq!(filed, expected);
    }

    /// The refusal names the class it was reached for, and the premise that was
    /// missing rather than a premise belonging to another pass.
    ///
    /// A type-keyed fact carries neither a node nor a function, so the name in
    /// the detail is the whole site: without it the line says a memset survives
    /// and never which class pays for it. And the blocker has to be this pass's
    /// own: a blocker naming a native body or a missing bounds-domain access is
    /// one a class cannot be told to supply.
    #[test]
    fn test_zero_init_refusal_names_the_class_and_its_own_premise() {
        let mut p = HirProgram::new();
        p.push_type(class("Bare"));
        let log = journal(&mut p);
        assert_eq!(log.len(), 1, "one verdict per class: {log:?}");
        assert_eq!(
            log[0].outcome,
            Outcome::Declined(Blocker::ClassHasNoConstructor)
        );
        assert!(
            log[0].detail.starts_with("Bare:"),
            "the record must name the class: {}",
            log[0].detail
        );
    }

    /// The other refusal — a constructor that returns with a field unset — is a
    /// different repair from "there is no constructor at all", so it is a
    /// different blocker.
    #[test]
    fn test_zero_init_unwritten_field_refusal_is_its_own_premise() {
        let mut p = HirProgram::new();
        let ty = p.push_type(class("Partial"));
        p.push_function(HirFunction {
            name: "Partial::__ctor".into(),
            kind: HirFunctionKind::Constructor {
                class: ty,
                self_param: ParamId::new(0),
            },
            ctor_inits_all: false,
            ..Default::default()
        });
        let log = journal(&mut p);
        assert_eq!(
            log[0].outcome,
            Outcome::Declined(Blocker::ConstructorLeavesAFieldUnwritten)
        );
        assert!(
            log[0].detail.starts_with("Partial:"),
            "the record must name the class: {}",
            log[0].detail
        );
    }

    /// The map covers the definitions that carry no class facts as well as the
    /// classes. A struct is allocated through the same pipeline and zeroed by
    /// the same rule, so a reader that looked the class facts up instead would
    /// find no entry for it and emit a memset the analysis proved dead — or
    /// lose the one it proved live.
    #[test]
    fn test_zero_init_covers_a_definition_that_carries_no_class_facts() {
        let mut p = HirProgram::new();
        let s = p.push_type(HirTypeDef::Struct {
            name: "S".into(),
            fields: Vec::new(),
            implements: Vec::new(),
            methods: Vec::new(),
            type_params: Vec::new(),
            type_args: Vec::new(),
            template_id: None,
            span: Span::dummy(),
        });
        super::run(&mut p);
        assert!(p.type_def(s).class_facts().is_none());
        assert_eq!(p.requires_zero_init.get(&s), Some(&true));
    }
}
