//! Subclass closure — per-class list of every concrete class that
//! `extends` it (transitively), including the class itself.
//!
//! Drives codegen's exception dispatch: a `catch (Expected e)` clause
//! must match every class whose `base` chain reaches `Expected`. The
//! historic codegen helper `catch_id_set` re-walked `program.types`
//! and called `class_extends(...)` for every type at every catch arm
//! — O(N×K) per program for N classes and K catches. The closure is
//! shape-stable across the program once the type table is finalised,
//! so we compute it once here and codegen reads `program.subclass_closure`
//! by lookup.
//!
//! # Order
//!
//! Each entry `subclass_closure[parent]` starts with `parent` itself,
//! then every subclass in declaration order (the same order
//! `program.types` iterates). Matching the historic
//! `iter::once(expected).chain(program.types.iter()…)` shape keeps the
//! generated dispatch IR bit-identical with the pre-stamp codegen.

use std::collections::HashMap;

use axle_hir::{HirProgram, HirTypeDef, TypeId};

/// Fill `program.subclass_closure` with one entry per class TypeId.
/// Idempotent: clears the map first so repeated runs don't accumulate.
pub(crate) fn run(program: &mut HirProgram) {
    program.subclass_closure.clear();
    let class_ids: Vec<TypeId> = program
        .types
        .iter()
        .filter_map(|(id, def)| matches!(def, HirTypeDef::Class { .. }).then_some(*id))
        .collect();
    let mut closure: HashMap<TypeId, Vec<TypeId>> = HashMap::with_capacity(class_ids.len());
    for parent in &class_ids {
        // Seed with the parent itself so callers can treat the list
        // as the complete dispatch table without prepending it.
        let mut ids: Vec<TypeId> = vec![*parent];
        for sub in &class_ids {
            if sub == parent {
                continue;
            }
            if program.class_extends(*sub, *parent) {
                ids.push(*sub);
            }
        }
        closure.insert(*parent, ids);
    }
    program.subclass_closure = closure;
}

#[cfg(test)]
mod tests {
    use super::*;
    use axle_hir::{HirProgram, HirTypeDef, TypeId};

    fn class(name: &str, base: Option<TypeId>) -> HirTypeDef {
        HirTypeDef::Class {
            name: name.into(),
            is_abstract: false,
            base,
            interfaces: Vec::new(),
            fields: Vec::new(),
            methods: Vec::new(),
            type_params: Vec::new(),
            type_args: Vec::new(),
            template_id: None,
            span: axle_diagnostics::Span::dummy(),
        }
    }

    #[test]
    fn flat_class_lists_itself() {
        let mut p = HirProgram::new();
        let a = p.push_type(class("A", None));
        run(&mut p);
        assert_eq!(p.subclass_closure[&a], vec![a]);
    }

    #[test]
    fn subclass_in_declaration_order() {
        let mut p = HirProgram::new();
        let a = p.push_type(class("A", None));
        let b = p.push_type(class("B", Some(a)));
        let c = p.push_type(class("C", Some(a)));
        run(&mut p);
        assert_eq!(p.subclass_closure[&a], vec![a, b, c]);
        assert_eq!(p.subclass_closure[&b], vec![b]);
    }

    #[test]
    fn transitive_chain_collected() {
        let mut p = HirProgram::new();
        let a = p.push_type(class("A", None));
        let b = p.push_type(class("B", Some(a)));
        let c = p.push_type(class("C", Some(b)));
        run(&mut p);
        assert_eq!(p.subclass_closure[&a], vec![a, b, c]);
        assert_eq!(p.subclass_closure[&b], vec![b, c]);
        assert_eq!(p.subclass_closure[&c], vec![c]);
    }
}
