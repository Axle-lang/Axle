//! Trait dispatch rows — per `(trait, class)` the concrete
//! `FunctionId` to run for each trait method, in contract order.
//!
//! **Rows, not a vtable.** Nothing this pass produces reaches the binary:
//! there is no table of function pointers, and codegen turns a row into a
//! `switch` over `__type_id` whose arms are direct calls. The map answers
//! "which body would each concrete type run" *at compile time* and dies with
//! the compilation, which is why an analysis may treat a trait call as a
//! closed set of ordinary call edges rather than an unresolvable indirect one.
//!
//! Axle has no fat pointers: a call through a trait-typed receiver
//! ([`axle_hir::HirCallTarget::TraitMethod`]) keeps the receiver a
//! plain object pointer and selects the concrete body at codegen via the
//! receiver's runtime `__type_id`. To do that without re-walking the
//! method tables per call site, this pass precomputes, for every
//! **concrete** class that implements a trait, the row of concrete
//! `FunctionId`s — one per method the trait contract declares, in the
//! same order as `HirTypeDef::Trait.methods`. Codegen reads
//! `program.trait_dispatch_rows[(trait, class)][method_index]`.
//!
//! Every class implementing a trait gets a row, keyed by the receiver's
//! runtime `__type_id`.
//! Conformance (every contract method has a matching body) is already
//! guaranteed by `hir_checks::trait_conformance` — this pass assumes
//! it and skips any contract method it cannot resolve rather than
//! re-diagnosing.

use std::collections::HashMap;

use axle_hir::{FunctionId, HirProgram, HirTypeDef, TypeId};

/// Fill `program.trait_dispatch_rows` with one row per
/// `(trait, concrete class)` pair where the class implements the
/// trait. Idempotent: clears the map first so repeated runs don't
/// accumulate.
pub(crate) fn run(program: &mut HirProgram) {
    program.trait_dispatch_rows = build_table(program);
}

/// The dispatch table as a value, derived from nothing but what
/// `hir_builder` produced (`types`, the implemented-trait closure, the method
/// resolution queries). Pure and idempotent, which is what lets an analysis
/// scheduled *before* [`run`] ask the same question without reordering the
/// schedule around a pass that mutates the program.
///
/// [`may_throw`](crate::hir_analyses::may_throw) is that caller: resolving a
/// trait call to its implementors is the difference between one precise set
/// of call edges and an `unresolvable` taint on every function that dispatches
/// through a trait. It must not read `program.trait_dispatch_rows` for it — that
/// field is empty until this pass assigns it — and it must not re-derive the
/// row, or the two answers can disagree about which body a call reaches while
/// codegen's `switch` follows only one of them.
pub(crate) fn build_table(program: &HirProgram) -> HashMap<(TypeId, TypeId), Vec<FunctionId>> {
    let mut table: HashMap<(TypeId, TypeId), Vec<FunctionId>> = HashMap::new();

    // An abstract instance is typed in its enclosing template's parameter space
    // and has no emitted body, so a row naming one would send a dispatch arm to
    // a function nobody defines.
    let concrete_classes: Vec<TypeId> = program
        .types
        .iter()
        .filter_map(|(id, def)| {
            (matches!(def, HirTypeDef::Class { .. }) && !program.class_is_abstract_instance(*id))
                .then_some(*id)
        })
        .collect();

    for class_id in concrete_classes {
        for iface in program.implemented_trait_closure(class_id) {
            if let Some(row) = build_row(program, class_id, iface) {
                table.insert((iface, class_id), row);
            }
        }
    }
    table
}

/// The same table re-keyed by **trait**: for one trait, every row (one per
/// implementing class) in table order.
///
/// Re-keyed once, here: two copies could disagree about which rows a trait
/// call reaches while codegen's `switch` follows only one of them.
pub(crate) fn build_by_trait(program: &HirProgram) -> HashMap<TypeId, Vec<Vec<FunctionId>>> {
    let mut by_trait: HashMap<TypeId, Vec<Vec<FunctionId>>> = HashMap::new();
    for ((trait_id, _class), row) in build_table(program) {
        by_trait.entry(trait_id).or_default().push(row);
    }
    by_trait
}

/// The dispatch row for `(iface, class_id)`: the concrete `FunctionId`
/// for each trait method, indexed in contract order. `None` if
/// `iface` is not a trait; a contract method with no resolvable
/// class body is left out (conformance already flagged it).
fn build_row(program: &HirProgram, class_id: TypeId, iface: TypeId) -> Option<Vec<FunctionId>> {
    let HirTypeDef::Trait { methods, .. } = program.type_def(iface) else {
        return None;
    };
    let row: Vec<FunctionId> = methods
        .iter()
        .filter_map(|m| {
            // A class-provided body (own or inherited) wins; otherwise a trait default
            // grafted onto the class (`trait_default_impls`) satisfies it — both lookups
            // are the shared `HirProgram` queries static dispatch and conformance use, so
            // the row cannot resolve a slot the other paths would reject.
            program
                .resolve_class_method_fid(class_id, &m.name)
                .or_else(|| program.trait_default_impl_for(class_id, &m.name))
        })
        .collect();
    // Only a complete row is a usable dispatch table; a short row means a
    // missing body (E0026 already emitted) — leave the pair absent.
    (row.len() == methods.len()).then_some(row)
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir::{naming, HirBlock, HirFunction, HirTraitMethod, HirType};

    use super::*;

    fn sp() -> Span {
        Span::dummy()
    }

    fn method_fn(class: &str, method: &str, ret: HirType) -> HirFunction {
        HirFunction {
            name: naming::llvm_name(class, method),
            return_type: ret,
            body: HirBlock::empty(sp()),
            ..Default::default()
        }
    }

    fn contract(name: &str, ret: HirType) -> HirTraitMethod {
        HirTraitMethod {
            name: name.into(),
            params: Vec::new(),
            return_type: ret,
            throws: Vec::new(),
            span: sp(),
            has_default: false,
        }
    }

    fn iface(name: &str, methods: Vec<HirTraitMethod>) -> HirTypeDef {
        HirTypeDef::Trait {
            name: name.into(),
            type_params: Vec::new(),
            methods,
            extends: Vec::new(),
            span: sp(),
        }
    }

    fn class(name: &str, traits: Vec<TypeId>, methods: Vec<FunctionId>) -> HirTypeDef {
        HirTypeDef::Class {
            name: name.into(),
            base: None,
            traits,
            fields: Vec::new(),
            methods,
            type_params: Vec::new(),
            type_args: Vec::new(),
            template_id: None,
            span: sp(),
            facts: Default::default(),
        }
    }

    #[test]
    fn test_trait_dispatch_rows_in_contract_order() {
        let mut p = HirProgram::new();
        let reader = p.push_type(iface(
            "Reader",
            vec![
                contract("read", HirType::I32),
                contract("close", HirType::Unit),
            ],
        ));
        // Methods declared in the reverse of contract order — the row
        // must still follow the contract, not the class declaration.
        let close = p.push_function(method_fn("Mem", "close", HirType::Unit));
        let read = p.push_function(method_fn("Mem", "read", HirType::I32));
        let mem = p.push_type(class("Mem", vec![reader], vec![close, read]));
        run(&mut p);
        assert_eq!(p.trait_dispatch_rows[&(reader, mem)], vec![read, close]);
    }

    /// A subclass that inherits its trait implementation from a base
    /// (`B extends A`, `A implements Reader`) must still get its own
    /// `(trait, B)` dispatch row: an instance of `B` carries `B`'s
    /// runtime `__type_id`, and codegen's per-row `switch` would reach
    /// `default → unreachable` without it.
    #[test]
    fn test_trait_dispatch_rows_inherited_impl_populates_subclass() {
        let mut p = HirProgram::new();
        let reader = p.push_type(iface("Reader", vec![contract("read", HirType::I32)]));
        let read = p.push_function(method_fn("Base", "read", HirType::I32));
        let base = p.push_type(class("Base", vec![reader], vec![read]));
        // `Derived extends Base`, implements no trait of its own and
        // declares no method — it inherits `read` through `base`.
        let derived = p.push_type(HirTypeDef::Class {
            name: "Derived".into(),
            base: Some(base),
            traits: Vec::new(),
            fields: Vec::new(),
            methods: Vec::new(),
            type_params: Vec::new(),
            type_args: Vec::new(),
            template_id: None,
            span: sp(),
            facts: Default::default(),
        });
        run(&mut p);
        assert_eq!(
            p.trait_dispatch_rows[&(reader, derived)],
            vec![read],
            "the subclass row resolves the inherited body through the base chain"
        );
        // The base keeps its own row too.
        assert_eq!(p.trait_dispatch_rows[&(reader, base)], vec![read]);
    }

    /// A class that omits a defaulted trait method still gets a complete
    /// dispatch row: the omitted slot resolves to the grafted default body
    /// recorded in `trait_default_impls`. Without this a call through a
    /// trait-typed receiver would hit an empty row and ICE in codegen.
    #[test]
    fn test_trait_dispatch_rows_grafted_default_fills_omitted_slot() {
        let mut p = HirProgram::new();
        let printable = p.push_type(iface(
            "Printable",
            vec![
                contract("show", HirType::String),
                HirTraitMethod {
                    has_default: true,
                    ..contract("print", HirType::Unit)
                },
            ],
        ));
        // `Label` provides `show` but omits the defaulted `print`.
        let show = p.push_function(method_fn("Label", "show", HirType::String));
        let label = p.push_type(class("Label", vec![printable], vec![show]));
        // The graft: a free fn carrying the default body, recorded for `print`.
        let print_default = p.push_function(method_fn("Label", "print", HirType::Unit));
        p.trait_default_impls.push(axle_hir::TraitDefaultImpl {
            class_id: label,
            method_name: "print".into(),
            trait_id: Some(printable),
            function: print_default,
        });
        run(&mut p);
        assert_eq!(
            p.trait_dispatch_rows[&(printable, label)],
            vec![show, print_default],
            "the omitted-but-defaulted slot resolves to the grafted body"
        );
    }
}
