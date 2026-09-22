//! RTTI layout analysis — which classes may **drop** their `__type_id`
//! header slot.
//!
//! Entry: a whole [`HirProgram`] after `trait_dispatch_rows` / `trait_box_synth`
//! / `trait_impl_closure` have finalised the dispatch tables. Exit:
//! [`axle_hir::ClassFacts::rtti`] on every class definition — the one reading,
//! taken by codegen's type declaration and tag addressing and by
//! `field_inline`'s monomorphism gate alike.
//!
//! The pass works in the negative: [`collect_polymorphic`] answers "which
//! classes are polymorphic", so the complement is what it has in hand. That
//! complement stays a local — [`stamp_layouts`] turns it into the positive
//! statement every consumer asks for, and a second spelling of one verdict
//! parked on the program is a second thing to keep true.
//!
//! # Why it exists
//!
//! A normal class carries a leading `__type_id : i32` header so a
//! polymorphic receiver can read its runtime tag (`rtti_tag`). Only two
//! sites ever read that tag: an `x is T` check (`expr::rtti`) and a trait
//! method dispatch (`expr::trait_dispatch`), both loading the leading
//! word off the object pointer. A class whose objects can reach neither
//! site never has its tag read, so the header — and the per-allocation
//! `store i32 tag` — is dead weight. Dropping it halves a small leaf
//! object (`{ i32 tag, i64 value }` → `{ i64 value }`) and, since the
//! arena/heap fast path streams fresh cache lines, roughly halves that
//! object's allocation memory traffic.
//!
//! # Soundness — the negative set, conservative by construction
//!
//! A class needs its header iff its tag can be read, i.e. an object of
//! that class can flow into an `is`/trait-dispatch receiver. That happens
//! exactly when the class participates in polymorphism:
//!
//! * it has a base (upcast-able) or is itself a base (a base-typed
//!   reference can hold it);
//! * it implements a trait, or appears as a trait implementer / value box
//!   in `trait_dispatch_rows` / `trait_impl_closure` (trait dispatch reads its
//!   tag);
//! * it is the static receiver class of some `TypeCheck`, or the target
//!   `against` of one (defensive — an `is` that typechecks already forces
//!   the target into a hierarchy).
//!
//! Everything **not** in that `needs` set — a `Class` with no base, no
//! subclass, no trait, never an `is`/dispatch receiver — is tagless. The
//! result is stored as the negative set: an un-run pass leaves it empty,
//! so every class keeps its header (today's behaviour). Throwable classes
//! are never listed — they keep the trailing-tag `ExceptionPayload` ABI
//! regardless (`rtti_tag`), and their catch dispatch matches by
//! `subclass_closure` name, not by reading the object tag.

use std::collections::HashSet;

use axle_hir::visitor::{walk_hir_block, walk_hir_expr, HirVisit};
use axle_hir::{HirExpr, HirExprKind, HirProgram, HirTypeDef, RttiLayout, TypeId};

/// Stamp [`axle_hir::ClassFacts::rtti`] on every class, `Tagless` where the
/// RTTI header is provably dead. Idempotent: a rerun over unchanged HIR
/// reaches the same verdict, including back from `Tagless` to `Tagged`.
pub(crate) fn run(program: &mut HirProgram) {
    stamp_layouts(program, &tagless_classes(program));
}

/// The classes whose header is dead — the pass's working form, because
/// [`collect_polymorphic`] answers the opposite question and the complement is
/// what is in hand. Never stored: the verdict every consumer reads is the
/// per-class stamp [`stamp_layouts`] turns this into.
fn tagless_classes(program: &HirProgram) -> HashSet<TypeId> {
    // The stdlib self-build freezes every stdlib class layout into
    // `stdlib.bc`; keep all headers here so a user unit (which excludes
    // stdlib classes from the drop) reproduces the identical layout. A
    // divergence would misread fields across the crate boundary.
    if program.is_stdlib_build {
        return HashSet::new();
    }
    let needs = collect_polymorphic(program);
    program
        .types
        .iter()
        .filter_map(|(id, def)| {
            // A stdlib class keeps its header: its layout is frozen in the
            // embedded `stdlib.bc`, so dropping the slot here would diverge
            // from the baked field offsets across the crate boundary.
            let is_droppable = matches!(def, HirTypeDef::Class { .. })
                && !program.class_is_throwable(*id)
                && !program.stdlib_classes.contains(id);
            (is_droppable && !needs.contains(id)).then_some(*id)
        })
        .collect()
}

/// Carry the verdict onto each class definition.
///
/// `tagless` is *negative* — membership means the header is dropped — while the
/// field states the answer outright, so the translation is `Tagless` for a
/// member and `Tagged` for everything else. Reported the other way round, every
/// unanalysed class would lose its tag slot and every `is` check would read the
/// first field as a type id.
///
/// Every class is written, not just the members, so a rerun that promotes a
/// class back to `Tagged` says so rather than leaving the earlier verdict.
fn stamp_layouts(program: &mut HirProgram, tagless: &HashSet<TypeId>) {
    for (id, def) in program.types.iter_mut() {
        if let Some(facts) = def.class_facts_mut() {
            facts.rtti = if tagless.contains(id) {
                RttiLayout::Tagless
            } else {
                RttiLayout::Tagged
            };
        }
    }
}

/// The over-approximated set of classes whose runtime tag can be read —
/// every class that participates in polymorphism. Missing a member here
/// would wrongly drop a live header (a miscompile), so each rule errs
/// toward inclusion.
fn collect_polymorphic(program: &HirProgram) -> HashSet<TypeId> {
    let mut needs: HashSet<TypeId> = HashSet::new();

    // Inheritance edges: a class with a base is upcast-able, and its base
    // is the static type a base-typed reference reads the tag through.
    for (id, def) in program.types.iter() {
        if let HirTypeDef::Class { base, traits, .. } = def {
            if let Some(b) = base {
                needs.insert(*id);
                needs.insert(*b);
            }
            if !traits.is_empty() {
                needs.insert(*id);
            }
        }
    }

    // Trait dispatch reads the receiver's tag and `switch`es on each
    // implementer's `TypeId`; every implementer (class or synthesised
    // value box) therefore needs its tag. Reading the finalised tables
    // rather than re-deriving the sets (CONV-001).
    for (trait_id, class_id) in program.trait_dispatch_rows.keys() {
        needs.insert(*trait_id);
        needs.insert(*class_id);
    }
    for ids in program.trait_impl_closure.values() {
        needs.extend(ids.iter().copied());
    }

    // `is` checks: `expr::rtti` loads the tag off the receiver, whose
    // runtime class ranges over `descendants_of(receiver static class)`.
    // Marking the static receiver class suffices for the whole closure:
    // every *proper* descendant has a `base`, so the inheritance rule
    // above already marked it, and the receiver class itself is marked
    // here — so a standalone `x is T` (T with no base/subclass) keeps T's
    // header too. The target `against` is marked defensively.
    let mut scanner = TypeCheckScanner { needs: &mut needs };
    for f in &program.functions {
        walk_hir_block(&mut scanner, &f.body);
    }

    needs
}

/// Marks the receiver static class (and defensively the target) of every
/// `is` check. Only `visit_expr` is overridden; the default descent
/// reaches a `TypeCheck` nested anywhere in the body.
struct TypeCheckScanner<'a> {
    needs: &'a mut HashSet<TypeId>,
}

impl HirVisit for TypeCheckScanner<'_> {
    fn visit_expr(&mut self, expr: &HirExpr) {
        if let HirExprKind::TypeCheck(t) = &expr.kind {
            if let Some(recv) = t.expr.ty.peel_class_id() {
                self.needs.insert(recv);
            }
            self.needs.insert(t.against);
        }
        walk_hir_expr(self, expr);
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir::{
        FunctionId, HirBlock, HirExpr, HirFunction, HirFunctionKind, HirNodeId, HirStmt,
        HirStmtKind, HirType, HirTypeCheck, LocalId,
    };

    use super::*;

    fn class(name: &str, base: Option<TypeId>, traits: Vec<TypeId>) -> HirTypeDef {
        HirTypeDef::Class {
            name: name.into(),
            base,
            traits,
            fields: Vec::new(),
            methods: Vec::new(),
            type_params: Vec::new(),
            type_args: Vec::new(),
            template_id: None,
            span: Span::dummy(),
            facts: Default::default(),
        }
    }

    /// The verdict stamped on `id`. A class the pass reached always carries
    /// one, so an absent `ClassFacts` here is the pass having skipped it.
    fn rtti_of(program: &HirProgram, id: TypeId) -> RttiLayout {
        program
            .type_def(id)
            .class_facts()
            .map(|f| f.rtti)
            .expect("every class definition carries facts")
    }

    // A plain leaf class — no base, no trait, never `is`-checked, not
    // stdlib — is the whole point: its tag is dead, so it goes tagless.
    #[test]
    fn test_rtti_layout_leaf_class_becomes_tagless() {
        let mut p = HirProgram::new();
        let leaf = p.push_type(class("Leaf", None, Vec::new()));
        run(&mut p);
        assert_eq!(rtti_of(&p, leaf), RttiLayout::Tagless);
    }

    // A class with a base is upcast-able, so a base-typed receiver can read
    // its tag — it must keep the header. The base itself has a subclass, so
    // it keeps the header too.
    #[test]
    fn test_rtti_layout_inheritance_keeps_header() {
        let mut p = HirProgram::new();
        let base = p.push_type(class("Base", None, Vec::new()));
        let derived = p.push_type(class("Derived", Some(base), Vec::new()));
        run(&mut p);
        assert_eq!(rtti_of(&p, base), RttiLayout::Tagged);
        assert_eq!(rtti_of(&p, derived), RttiLayout::Tagged);
    }

    // A trait implementer's tag is read by trait dispatch — keep the header.
    #[test]
    fn test_rtti_layout_trait_impl_keeps_header() {
        let mut p = HirProgram::new();
        let tr = p.push_type(HirTypeDef::Trait {
            name: "T".into(),
            methods: Vec::new(),
            extends: Vec::new(),
            span: Span::dummy(),
        });
        let impl_class = p.push_type(class("Impl", None, vec![tr]));
        run(&mut p);
        assert_eq!(rtti_of(&p, impl_class), RttiLayout::Tagged);
    }

    // A stdlib class's layout is frozen in `stdlib.bc`; it must keep its
    // header regardless of usage, or the user unit diverges from the baked
    // field offsets.
    #[test]
    fn test_rtti_layout_stdlib_class_keeps_header() {
        let mut p = HirProgram::new();
        let s = p.push_type(class("Path", None, Vec::new()));
        p.stdlib_classes.insert(s);
        run(&mut p);
        assert_eq!(rtti_of(&p, s), RttiLayout::Tagged);
    }

    // The stdlib self-build must keep every header so its `stdlib.bc`
    // layout matches every user unit's reproduction of it.
    #[test]
    fn test_rtti_layout_stdlib_build_keeps_all_headers() {
        let mut p = HirProgram::new();
        let leaf = p.push_type(class("Leaf", None, Vec::new()));
        p.is_stdlib_build = true;
        run(&mut p);
        assert_eq!(rtti_of(&p, leaf), RttiLayout::Tagged);
    }

    // A class used as the receiver of an `x is T` check has its tag loaded
    // at the check site — keep the header even though it is otherwise a
    // standalone leaf.
    #[test]
    fn test_rtti_layout_is_check_receiver_keeps_header() {
        let mut p = HirProgram::new();
        let checked = p.push_type(class("Checked", None, Vec::new()));
        let other = p.push_type(class("Other", None, Vec::new()));
        // `fn f() { (recv : Checked) is Other; }`
        let recv = HirExpr::new(
            HirNodeId::new(1),
            Span::dummy(),
            HirType::HeapOwned(Box::new(HirType::User(checked))),
            HirExprKind::Local(LocalId::new(0)),
        );
        let check = HirExpr::new(
            HirNodeId::new(2),
            Span::dummy(),
            HirType::Bool,
            HirExprKind::TypeCheck(HirTypeCheck {
                expr: Box::new(recv),
                against: other,
            }),
        );
        let body = HirBlock::new(
            vec![HirStmt::new(HirStmtKind::Expression(check), Span::dummy())],
            Span::dummy(),
        );
        p.push_function(HirFunction {
            kind: HirFunctionKind::Free,
            id: FunctionId::new(0),
            name: "f".into(),
            body,
            span: Span::dummy(),
            ..Default::default()
        });
        run(&mut p);
        // The receiver's tag is loaded → header kept.
        assert_eq!(rtti_of(&p, checked), RttiLayout::Tagged);
    }

    /// Every class carries a verdict, and only the ones whose tag is dead carry
    /// `Tagless`. The direction is what matters: reported the other way round, a
    /// live header is dropped and every `is` check reads the first field as a
    /// type id.
    #[test]
    fn test_rtti_layout_stamps_every_class_and_only_the_dead_tags_are_tagless() {
        let mut p = HirProgram::new();
        let base = p.push_type(class("Base", None, Vec::new()));
        let derived = p.push_type(class("Derived", Some(base), Vec::new()));
        let leaf = p.push_type(class("Leaf", None, Vec::new()));
        run(&mut p);
        let tagless: Vec<TypeId> = p
            .types
            .iter()
            .filter(|(_, d)| {
                d.class_facts()
                    .is_some_and(|f| matches!(f.rtti, RttiLayout::Tagless))
            })
            .map(|(id, _)| *id)
            .collect();
        assert_eq!(tagless, vec![leaf], "only the leaf's tag is dead");
        assert_eq!(rtti_of(&p, base), RttiLayout::Tagged);
        assert_eq!(rtti_of(&p, derived), RttiLayout::Tagged);
    }

    /// The stdlib self-build keeps every header, and the field must say
    /// `Tagged` rather than inheriting a stale verdict from an earlier run.
    #[test]
    fn test_rtti_layout_stdlib_build_stamps_every_class_tagged() {
        let mut p = HirProgram::new();
        let leaf = p.push_type(class("Leaf", None, Vec::new()));
        run(&mut p);
        assert_eq!(rtti_of(&p, leaf), RttiLayout::Tagless);
        p.is_stdlib_build = true;
        run(&mut p);
        assert_eq!(
            rtti_of(&p, leaf),
            RttiLayout::Tagged,
            "the stdlib build keeps every header, and the field says so"
        );
    }
}
