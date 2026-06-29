//! Trait dispatch table — per `(trait, class)` the concrete
//! `FunctionId` to run for each trait method, in contract order.
//!
//! Axle has no fat pointers: a call through a trait-typed receiver
//! ([`axle_hir::HirCallTarget::TraitMethod`]) keeps the receiver a
//! plain object pointer and selects the concrete body at codegen via the
//! receiver's runtime `__type_id`. To do that without re-walking the
//! method tables per call site, this pass precomputes, for every
//! **concrete** class that implements a trait, the row of concrete
//! `FunctionId`s — one per method the trait contract declares, in the
//! same order as `HirTypeDef::Trait.methods`. Codegen reads
//! `program.trait_vtables[(trait, class)][method_index]`.
//!
//! Every class implementing a trait gets a row, keyed by the receiver's
//! runtime `__type_id`.
//! Conformance (every contract method has a matching body) is already
//! guaranteed by `hir_checks::trait_conformance` — this pass assumes
//! it and skips any contract method it cannot resolve rather than
//! re-diagnosing.

use std::collections::HashMap;

use axle_hir::naming::LLVM_SEP;
use axle_hir::program::collect_trait_closure;
use axle_hir::{FunctionId, HirProgram, HirTypeDef, TypeId};

/// Fill `program.trait_vtables` with one row per
/// `(trait, concrete class)` pair where the class implements the
/// trait. Idempotent: clears the map first so repeated runs don't
/// accumulate.
pub(crate) fn run(program: &mut HirProgram) {
    program.trait_vtables.clear();
    let mut table: HashMap<(TypeId, TypeId), Vec<FunctionId>> = HashMap::new();

    let concrete_classes: Vec<TypeId> = program
        .types
        .iter()
        .filter_map(|(id, def)| matches!(def, HirTypeDef::Class { .. }).then_some(*id))
        .collect();

    for class_id in concrete_classes {
        for iface in implemented_traits(program, class_id) {
            if let Some(row) = build_row(program, class_id, iface) {
                table.insert((iface, class_id), row);
            }
        }
    }
    program.trait_vtables = table;
}

/// Every trait in `class_id`'s implements closure: each directly
/// implemented trait plus everything it transitively `extends`.
fn implemented_traits(program: &HirProgram, class_id: TypeId) -> Vec<TypeId> {
    let mut out: Vec<TypeId> = Vec::new();
    for cls in program.base_chain(class_id) {
        let HirTypeDef::Class { traits, .. } = program.type_def(cls) else {
            continue;
        };
        for &i in traits {
            collect_trait_closure(program, i, &mut out);
        }
    }
    out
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
            // A class-provided body (own or inherited) wins; otherwise the
            // contract method may be satisfied by a trait default grafted
            // onto the class (`trait_default_impls`), whose leading param is
            // the class receiver — exactly the vtable-row call shape.
            resolve_class_method(program, class_id, &m.name)
                .or_else(|| resolve_default_impl(program, class_id, &m.name))
        })
        .collect();
    // Only a complete row is a usable dispatch table; a short row means a
    // missing body (E0026 already emitted) — leave the pair absent.
    (row.len() == methods.len()).then_some(row)
}

/// The grafted trait-default `FunctionId` for `method` on `class_id` (or a
/// base in its chain), recorded in `program.trait_default_impls` when the
/// class omits a defaulted contract method. Mirrors the chain lookup
/// `try_trait_default_method` uses for static dispatch, so a call through a
/// trait-typed receiver lands on the same body.
fn resolve_default_impl(
    program: &HirProgram,
    class_id: TypeId,
    method: &str,
) -> Option<FunctionId> {
    let chain: Vec<TypeId> = program.base_chain(class_id).collect();
    program.trait_default_impls.iter().find_map(|d| {
        (d.method_name == method && chain.contains(&d.class_id)).then_some(d.function)
    })
}

/// The most-derived `FunctionId` named `method` reachable on `class_id`
/// through its `base` chain, or `None` if no class in the chain declares
/// it.
fn resolve_class_method(
    program: &HirProgram,
    class_id: TypeId,
    method: &str,
) -> Option<FunctionId> {
    program.base_chain(class_id).find_map(|c| {
        let HirTypeDef::Class {
            methods,
            name: class_name,
            ..
        } = program.type_def(c)
        else {
            return None;
        };
        methods
            .iter()
            .copied()
            .find(|&fid| method_name_matches(&program.function(fid).name, class_name, method))
    })
}

/// Whether `fn_name` denotes the method named `method` on `class_name`,
/// in either form a class body can carry: the dotted `Class.method` of a
/// user/local definition, or the FFI link symbol
/// (`__axle_stdlib_<mod>_<Class>_<method>`) of a stdlib method synthesised
/// from `stdlib_meta.bin` — the latter has no [`LLVM_SEP`], so the dotted
/// extraction alone would miss it and leave the dispatch row short.
fn method_name_matches(fn_name: &str, class_name: &str, method: &str) -> bool {
    if simple_method_name(fn_name) == method {
        return true;
    }
    fn_name.ends_with(&axle_common::abi::symbol_dispatch::method_symbol_suffix(
        class_name, method,
    ))
}

/// Simple method name (`"read"`) from a mangled function name
/// (`"Mem.read"`). Falls back to the whole name when no separator is
/// present.
fn simple_method_name(name: &str) -> &str {
    match name.rsplit_once(LLVM_SEP) {
        Some((_, m)) => m,
        None => name,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axle_diagnostics::Span;
    use axle_hir::{HirBlock, HirFunction, HirTraitMethod, HirType};

    fn sp() -> Span {
        Span::dummy()
    }

    fn method_fn(class: &str, method: &str, ret: HirType) -> HirFunction {
        HirFunction {
            name: axle_hir::naming::llvm_name(class, method),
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
        }
    }

    #[test]
    fn test_trait_vtables_row_in_contract_order() {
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
        assert_eq!(p.trait_vtables[&(reader, mem)], vec![read, close]);
    }

    /// A subclass that inherits its trait implementation from a base
    /// (`B extends A`, `A implements Reader`) must still get its own
    /// `(trait, B)` dispatch row: an instance of `B` carries `B`'s
    /// runtime `__type_id`, and codegen's per-row `switch` would reach
    /// `default → unreachable` without it.
    #[test]
    fn test_trait_vtables_inherited_impl_populates_subclass() {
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
        });
        run(&mut p);
        assert_eq!(
            p.trait_vtables[&(reader, derived)],
            vec![read],
            "the subclass row resolves the inherited body through the base chain"
        );
        // The base keeps its own row too.
        assert_eq!(p.trait_vtables[&(reader, base)], vec![read]);
    }

    /// A class that omits a defaulted trait method still gets a complete
    /// dispatch row: the omitted slot resolves to the grafted default body
    /// recorded in `trait_default_impls`. Without this a call through a
    /// trait-typed receiver would hit an empty row and ICE in codegen.
    #[test]
    fn test_trait_vtables_grafted_default_fills_omitted_slot() {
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
            function: print_default,
        });
        run(&mut p);
        assert_eq!(
            p.trait_vtables[&(printable, label)],
            vec![show, print_default],
            "the omitted-but-defaulted slot resolves to the grafted body"
        );
    }
}
