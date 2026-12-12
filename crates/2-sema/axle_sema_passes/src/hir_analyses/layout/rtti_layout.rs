//! RTTI layout analysis — which classes may **drop** their `__type_id` header
//! slot, stamped as [`axle_hir::program::ClassFacts::rtti`] (`Tagged` / `Tagless`).
//!
//! ## Why the header can go
//!
//! Every class carries a `__type_id` slot for dynamic dispatch and `instanceof`
//! tests. A class never used polymorphically — never upcast to a base pointer,
//! never the subject of a dynamic test — has a header nothing reads at runtime,
//! and dropping it saves the slot and the tag write on every construction. The
//! verdict is per class, driven by whether any polymorphic use reaches it.
//!
//! ## The pass works in the negative
//!
//! [`collect_polymorphic`] answers "which classes are polymorphic"; the
//! complement is what is in hand. [`stamp_layouts`] turns that
//! [`tagless_classes`] set into the positive per-class stamp every consumer
//! reads — a second spelling of one verdict parked on the program is a second
//! thing to keep true, so the working set is never stored.
//!
//! ## Entry / Exit and the readers
//!
//! Entry: a whole [`HirProgram`] after `trait_dispatch_rows` / `trait_box_synth`
//! / `trait_impl_closure` have finalised the dispatch tables. Exit: the stamp on
//! every class definition, the one writing, taken by codegen's type declaration
//! and tag addressing and by `field_inline`'s monomorphism gate alike.

use std::collections::HashSet;

use axle_hir_core::ids::TypeId;
use axle_hir_core::verdict::RttiLayout;

use axle_hir::expr::{HirExpr, HirExprKind};
use axle_hir::program::{HirProgram, HirTypeDef};
use axle_hir::visitor::{walk_hir_block, walk_hir_expr, HirVisit};

/// Stamp [`axle_hir::program::ClassFacts::rtti`] on every class, `Tagless` where the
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
    let boundary = stdlib_boundary_classes(program);
    program
        .types
        .iter()
        .filter_map(|(id, def)| {
            // A stdlib class keeps its header: its layout is frozen in the
            // embedded `stdlib.bc`, so dropping the slot here would diverge
            // from the baked field offsets across the crate boundary.
            let is_droppable = matches!(def, HirTypeDef::Class { .. })
                && !program.class_is_throwable(*id)
                && !layout_is_frozen(program, *id, def, &boundary);
            (is_droppable && !needs.contains(id)).then_some(*id)
        })
        .collect()
}

/// Whether `id`'s layout is shared with `stdlib.bc` and so must be reproduced
/// with its header.
///
/// Every class synthesised from the metadata is, except a generic
/// instantiation that stays inside this unit: its methods are carried bodies
/// emitted into the user module, so the only code that addresses its fields is
/// code this build lays out itself. It still counts as frozen when a value of
/// it can reach `stdlib.bc` — see [`stdlib_boundary_classes`].
fn layout_is_frozen(
    program: &HirProgram,
    id: TypeId,
    def: &HirTypeDef,
    boundary: &HashSet<TypeId>,
) -> bool {
    program.stdlib_classes.contains(&id)
        && (boundary.contains(&id) || !is_unit_local_instance(program, def))
}

/// A generic instantiation whose every method is defined in this unit.
///
/// A method left `is_native` is a declaration resolved against `stdlib.bc`, so
/// the instance would have a compiled counterpart there. Instances are the only
/// classes with a `template_id`, and the instantiator clones carried bodies
/// whose `link_symbol` is empty, which codegen defines under a unit-private
/// name.
fn is_unit_local_instance(program: &HirProgram, def: &HirTypeDef) -> bool {
    let HirTypeDef::Class {
        template_id: Some(_),
        type_args,
        methods,
        ..
    } = def
    else {
        return false;
    };
    !type_args.is_empty()
        && methods
            .iter()
            .all(|fid| program.try_function(*fid).is_some_and(|f| !f.is_native))
}

/// The classes a value can carry across the `stdlib.bc` boundary, closed over
/// field types and type arguments.
///
/// Seeds: every class named in the signature of a declaration resolved against
/// `stdlib.bc` (`is_native`), and every class named by a field of a frozen
/// stdlib class that is not itself a unit-local instance. A compiled stdlib
/// function can only handle a type its own source names, and the stdlib source
/// applies no generic template to arguments, so an instance minted from user
/// code lands in no seed; the signature scan is what keeps that true if one
/// ever appears. The closure follows what such a value can hand back: a field
/// of an exposed class, or an element type of an exposed instance, is read by
/// both units at the offsets of the same layout.
fn stdlib_boundary_classes(program: &HirProgram) -> HashSet<TypeId> {
    let mut reached: HashSet<TypeId> = HashSet::new();
    for f in program.functions.iter().filter(|f| f.is_native) {
        for p in &f.params {
            p.ty.collect_class_ids(&mut reached);
        }
        f.return_type.collect_class_ids(&mut reached);
    }
    for id in &program.stdlib_classes {
        let Some((_, def)) = program.types.get(id.0 as usize) else {
            continue;
        };
        if !is_unit_local_instance(program, def) {
            for field in def.declared_fields() {
                field.ty.collect_class_ids(&mut reached);
            }
        }
    }
    let mut pending: Vec<TypeId> = reached.iter().copied().collect();
    while let Some(id) = pending.pop() {
        let Some((_, def)) = program.types.get(id.0 as usize) else {
            continue;
        };
        let mut next: HashSet<TypeId> = HashSet::new();
        for field in def.declared_fields() {
            field.ty.collect_class_ids(&mut next);
        }
        if let HirTypeDef::Class { type_args, .. } = def {
            for arg in type_args {
                arg.collect_class_ids(&mut next);
            }
        }
        pending.extend(next.into_iter().filter(|n| reached.insert(*n)));
    }
    reached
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

    // `is` checks: `expr::rtti` loads the tag off the receiver, whose runtime class
    // ranges over `descendants_of(receiver static class)`. Marking the static receiver
    // class suffices for the whole closure — every *proper* descendant has a `base`, so
    // the inheritance rule marked it — and a standalone `x is T` keeps T's header too.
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
    use axle_hir_core::ids::{FunctionId, HirNodeId, LocalId};
    use axle_hir_core::ty::HirType;
    use axle_hir_core::verdict::HirFunctionKind;

    use axle_hir::expr::{HirExpr, HirTypeCheck};
    use axle_hir::program::HirFunction;
    use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};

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
            type_params: Vec::new(),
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

    /// A generic instantiation of a stdlib template, minted for this unit.
    fn instance(template: TypeId, traits: Vec<TypeId>) -> HirTypeDef {
        HirTypeDef::Class {
            name: "Bag<i64>".into(),
            base: None,
            traits,
            fields: Vec::new(),
            methods: Vec::new(),
            type_params: Vec::new(),
            type_args: vec![HirType::I64],
            template_id: Some(template),
            span: Span::dummy(),
            facts: Default::default(),
        }
    }

    /// A program holding a stdlib template and one instance of it, both in
    /// `stdlib_classes` as the instantiator registers them.
    fn program_with_instance(traits: Vec<TypeId>) -> (HirProgram, TypeId) {
        let mut p = HirProgram::new();
        let template = p.push_type(class("Bag", None, Vec::new()));
        p.stdlib_classes.insert(template);
        let inst = p.push_type(instance(template, traits));
        p.stdlib_classes.insert(inst);
        (p, inst)
    }

    // An instance whose methods are all emitted in this unit and which no
    // `stdlib.bc` declaration can hand back shares its layout with nobody, so
    // its dead header goes. Its template keeps the header: the template is
    // the layout the stdlib build froze.
    #[test]
    fn test_rtti_layout_unit_local_instance_becomes_tagless() {
        let (mut p, inst) = program_with_instance(Vec::new());
        run(&mut p);
        assert_eq!(rtti_of(&p, inst), RttiLayout::Tagless);
        assert_eq!(rtti_of(&p, TypeId::new(0)), RttiLayout::Tagged);
    }

    // The exemption lifts only the *forced* header: a trait the instance
    // implements still makes its tag readable.
    #[test]
    fn test_rtti_layout_instance_with_trait_keeps_header() {
        let mut p = HirProgram::new();
        let tr = p.push_type(HirTypeDef::Trait {
            name: "T".into(),
            type_params: Vec::new(),
            methods: Vec::new(),
            extends: Vec::new(),
            span: Span::dummy(),
        });
        let template = p.push_type(class("Bag", None, vec![tr]));
        p.stdlib_classes.insert(template);
        let inst = p.push_type(instance(template, vec![tr]));
        p.stdlib_classes.insert(inst);
        run(&mut p);
        assert_eq!(rtti_of(&p, inst), RttiLayout::Tagged);
    }

    // A declaration resolved against `stdlib.bc` that returns the instance
    // means the compiled side builds objects of that layout: keep the header.
    #[test]
    fn test_rtti_layout_instance_returned_by_native_fn_keeps_header() {
        let (mut p, inst) = program_with_instance(Vec::new());
        p.push_function(HirFunction {
            kind: HirFunctionKind::Free,
            id: FunctionId::new(0),
            name: "makeBag".into(),
            is_native: true,
            return_type: HirType::HeapOwned(Box::new(HirType::User(inst))),
            span: Span::dummy(),
            ..Default::default()
        });
        run(&mut p);
        assert_eq!(rtti_of(&p, inst), RttiLayout::Tagged);
    }

    // The closure follows type arguments: an instance stored as the element
    // of an exposed instance is read by both units.
    #[test]
    fn test_rtti_layout_instance_nested_in_exposed_instance_keeps_header() {
        let (mut p, inner) = program_with_instance(Vec::new());
        let template = TypeId::new(0);
        let mut outer_def = instance(template, Vec::new());
        if let HirTypeDef::Class { type_args, .. } = &mut outer_def {
            *type_args = vec![HirType::HeapOwned(Box::new(HirType::User(inner)))];
        }
        let outer = p.push_type(outer_def);
        p.stdlib_classes.insert(outer);
        p.push_function(HirFunction {
            kind: HirFunctionKind::Free,
            id: FunctionId::new(0),
            name: "makeBags".into(),
            is_native: true,
            return_type: HirType::HeapOwned(Box::new(HirType::User(outer))),
            span: Span::dummy(),
            ..Default::default()
        });
        run(&mut p);
        assert_eq!(rtti_of(&p, outer), RttiLayout::Tagged);
        assert_eq!(rtti_of(&p, inner), RttiLayout::Tagged);
    }

    // A method left as a `stdlib.bc` declaration means a compiled twin of the
    // instance exists there: keep the header.
    #[test]
    fn test_rtti_layout_instance_with_native_method_keeps_header() {
        let (mut p, inst) = program_with_instance(Vec::new());
        let fid = p.push_function(HirFunction {
            kind: HirFunctionKind::Free,
            id: FunctionId::new(0),
            name: "Bag.size".into(),
            is_native: true,
            span: Span::dummy(),
            ..Default::default()
        });
        if let Some(HirTypeDef::Class { methods, .. }) = p.types_def_mut(inst) {
            methods.push(fid);
        }
        run(&mut p);
        assert_eq!(rtti_of(&p, inst), RttiLayout::Tagged);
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
