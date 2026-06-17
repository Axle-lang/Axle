//! Interface dispatch table — per `(interface, class)` the concrete
//! `FunctionId` to run for each interface method, in contract order.
//!
//! Axle has no fat pointers: a call through an interface-typed receiver
//! ([`axle_hir::HirCallTarget::InterfaceMethod`]) keeps the receiver a
//! plain object pointer and selects the concrete body at codegen via the
//! receiver's runtime `__type_id`. To do that without re-walking the
//! method tables per call site, this pass precomputes, for every
//! **concrete** class that implements an interface, the row of concrete
//! `FunctionId`s — one per method the interface contract declares, in the
//! same order as `HirTypeDef::Interface.methods`. Codegen reads
//! `program.interface_vtables[(interface, class)][method_index]`.
//!
//! Only concrete classes get a row: an `abstract` class is never
//! instantiated, so its `__type_id` never reaches a dispatch site.
//! Conformance (every contract method has a matching body) is already
//! guaranteed by `hir_checks::interface_conformance` — this pass assumes
//! it and skips any contract method it cannot resolve rather than
//! re-diagnosing.

use std::collections::HashMap;

use axle_hir::naming::LLVM_SEP;
use axle_hir::{FunctionId, HirProgram, HirTypeDef, TypeId};

/// Fill `program.interface_vtables` with one row per
/// `(interface, concrete class)` pair where the class implements the
/// interface. Idempotent: clears the map first so repeated runs don't
/// accumulate.
pub(crate) fn run(program: &mut HirProgram) {
    program.interface_vtables.clear();
    let mut table: HashMap<(TypeId, TypeId), Vec<FunctionId>> = HashMap::new();

    let concrete_classes: Vec<TypeId> = program
        .types
        .iter()
        .filter_map(|(id, def)| {
            matches!(
                def,
                HirTypeDef::Class {
                    is_abstract: false,
                    ..
                }
            )
            .then_some(*id)
        })
        .collect();

    for class_id in concrete_classes {
        for iface in implemented_interfaces(program, class_id) {
            if let Some(row) = build_row(program, class_id, iface) {
                table.insert((iface, class_id), row);
            }
        }
    }
    program.interface_vtables = table;
}

/// Every interface in `class_id`'s implements closure: each directly
/// implemented interface plus everything it transitively `extends`.
fn implemented_interfaces(program: &HirProgram, class_id: TypeId) -> Vec<TypeId> {
    let mut out: Vec<TypeId> = Vec::new();
    for cls in program.base_chain(class_id) {
        let HirTypeDef::Class { interfaces, .. } = program.type_def(cls) else {
            continue;
        };
        for &i in interfaces {
            collect_interface_closure(program, i, &mut out);
        }
    }
    out
}

/// Collect `start` and every interface reachable through `extends` into
/// `out` (dedup-preserving). Depth-capped against a malformed cyclic
/// interface graph.
fn collect_interface_closure(program: &HirProgram, start: TypeId, out: &mut Vec<TypeId>) {
    let mut stack = vec![start];
    let mut depth = 0;
    while let Some(i) = stack.pop() {
        if depth > axle_common::limits::MAX_INHERITANCE_DEPTH {
            return;
        }
        depth += 1;
        if let HirTypeDef::Interface { extends, .. } = program.type_def(i) {
            if !out.contains(&i) {
                out.push(i);
            }
            stack.extend_from_slice(extends);
        }
    }
}

/// The dispatch row for `(iface, class_id)`: the concrete `FunctionId`
/// for each interface method, indexed in contract order. `None` if
/// `iface` is not an interface; a contract method with no resolvable
/// class body is left out (conformance already flagged it).
fn build_row(program: &HirProgram, class_id: TypeId, iface: TypeId) -> Option<Vec<FunctionId>> {
    let HirTypeDef::Interface { methods, .. } = program.type_def(iface) else {
        return None;
    };
    let row: Vec<FunctionId> = methods
        .iter()
        .filter_map(|m| resolve_class_method(program, class_id, &m.name))
        .collect();
    // Only a complete row is a usable dispatch table; a short row means a
    // missing body (E0026 already emitted) — leave the pair absent.
    (row.len() == methods.len()).then_some(row)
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
    use axle_hir::{HirBlock, HirFunction, HirInterfaceMethod, HirType};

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

    fn contract(name: &str, ret: HirType) -> HirInterfaceMethod {
        HirInterfaceMethod {
            name: name.into(),
            params: Vec::new(),
            return_type: ret,
            throws: Vec::new(),
            span: sp(),
        }
    }

    fn iface(name: &str, methods: Vec<HirInterfaceMethod>) -> HirTypeDef {
        HirTypeDef::Interface {
            name: name.into(),
            methods,
            extends: Vec::new(),
            span: sp(),
        }
    }

    fn class(
        name: &str,
        is_abstract: bool,
        interfaces: Vec<TypeId>,
        methods: Vec<FunctionId>,
    ) -> HirTypeDef {
        HirTypeDef::Class {
            name: name.into(),
            is_abstract,
            base: None,
            interfaces,
            fields: Vec::new(),
            methods,
            type_params: Vec::new(),
            type_args: Vec::new(),
            template_id: None,
            span: sp(),
        }
    }

    #[test]
    fn test_interface_vtables_row_in_contract_order() {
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
        let mem = p.push_type(class("Mem", false, vec![reader], vec![close, read]));
        run(&mut p);
        assert_eq!(p.interface_vtables[&(reader, mem)], vec![read, close]);
    }

    #[test]
    fn test_abstract_class_gets_no_row() {
        let mut p = HirProgram::new();
        let reader = p.push_type(iface("Reader", vec![contract("read", HirType::I32)]));
        let read = p.push_function(method_fn("Base", "read", HirType::I32));
        let base = p.push_type(class("Base", true, vec![reader], vec![read]));
        run(&mut p);
        assert!(!p.interface_vtables.contains_key(&(reader, base)));
    }
}
