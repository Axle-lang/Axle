//! Interface-conformance enforcement — `E0026`, `E0029`.
//!
//! A `class C implements I` promises a concrete body for every method
//! `I` (and every interface `I` transitively `extends`) declares. Axle
//! has no virtual dispatch, so the promise is a compile-time
//! obligation: a call through an `I`-typed receiver
//! ([`HirCallTarget::InterfaceMethod`]) selects the class body by RTTI,
//! and a missing or mis-typed body would dispatch to nothing.
//!
//! This pass walks each **concrete** class (an `abstract` class is
//! exempt — it cannot be instantiated, so no RTTI row is ever built for
//! it) and, for every interface method in its `implements` closure:
//!
//! - **E0026** — the class (or a base) provides no method of that name.
//! - **E0029** — a same-named method exists but its parameter types or
//!   return type do not match the contract.
//!
//! Runs after [`super::abstract_methods`]: an abstract class that
//! legitimately leaves an interface method abstract is filtered here by
//! the `is_abstract` skip, and the abstract-contract diagnostics have
//! already fired for the concrete-subclass case.

use crate::error::SemanticError;
use axle_hir::naming::LLVM_SEP;
use axle_hir::{HirFunction, HirInterfaceMethod, HirProgram, HirType, HirTypeDef, TypeId};

/// Run the interface-conformance checks over `program`.
pub(crate) fn check(program: &HirProgram, errors: &mut Vec<SemanticError>) {
    for (id, def) in &program.types {
        let HirTypeDef::Class {
            is_abstract: false,
            name: class_name,
            interfaces,
            span: class_span,
            ..
        } = def
        else {
            continue;
        };
        // A synthesised stdlib class (e.g. `FileInputStream` materialised
        // from `stdlib_meta.bin`) exposes body-less `native` methods whose
        // names are the FFI link symbols, not the dotted `Class.method`
        // form `resolve_class_method` matches on — so the lookup below
        // would spuriously report every contract method missing. Its
        // conformance was already verified when the stdlib itself compiled
        // (local interface + real bodies). Skip it; a *user* class that
        // implements a stdlib interface carries real dotted-name bodies and
        // is still checked.
        if is_synthesized_stdlib_class(program, *id) {
            continue;
        }
        // The full implements closure: each directly-implemented
        // interface plus everything it `extends`.
        let mut ifaces: Vec<TypeId> = Vec::new();
        for &i in interfaces {
            collect_interface_closure(program, i, &mut ifaces);
        }
        for iface in ifaces {
            check_class_against_interface(program, *id, class_name, *class_span, iface, errors);
        }
    }
}

/// Whether `class_id` was synthesised from stdlib metadata rather than
/// declared in this compilation unit. Such a class carries at least one
/// `native` method whose name is the FFI-mangled link symbol (no
/// [`LLVM_SEP`]); a user/local class declares dotted `Class.method`
/// bodies and never a native-mangled one.
fn is_synthesized_stdlib_class(program: &HirProgram, class_id: TypeId) -> bool {
    let HirTypeDef::Class { methods, .. } = program.type_def(class_id) else {
        return false;
    };
    methods.iter().any(|&fid| {
        let f = program.function(fid);
        f.is_native && !f.name.contains(LLVM_SEP)
    })
}

/// Collect `start` and every interface reachable from it through
/// `extends` into `out` (dedup-preserving). The `!out.contains(&i)`
/// dedup already stops a cyclic `extends` graph; the only remaining
/// guard needed is a hard ceiling against a malformed program, and the
/// safe ceiling is the type count — a closure can never visit more
/// distinct interfaces than there are types. Capping on the visited
/// count (rather than a pop counter against `MAX_INHERITANCE_DEPTH`)
/// avoids truncating a *wide* but shallow closure
/// (`interface I extends A, B, C, …` with many direct parents), which a
/// pop counter would abandon mid-way and silently drop contract methods
/// from (a false-negative E0026).
fn collect_interface_closure(program: &HirProgram, start: TypeId, out: &mut Vec<TypeId>) {
    let mut stack = vec![start];
    while let Some(i) = stack.pop() {
        // A well-formed closure visits each interface once; exceeding the
        // total type count means a malformed graph defeated the dedup —
        // bail rather than spin.
        if out.len() > program.types.len() {
            return;
        }
        if let HirTypeDef::Interface { extends, .. } = program.type_def(i) {
            if !out.contains(&i) {
                out.push(i);
            }
            stack.extend_from_slice(extends);
        }
    }
}

/// Check that concrete class `class_id` provides a matching body for
/// every method declared by `iface`.
fn check_class_against_interface(
    program: &HirProgram,
    class_id: TypeId,
    class_name: &str,
    class_span: axle_diagnostics::Span,
    iface: TypeId,
    errors: &mut Vec<SemanticError>,
) {
    let HirTypeDef::Interface {
        name: iface_name,
        methods,
        ..
    } = program.type_def(iface)
    else {
        return;
    };
    for contract in methods {
        match resolve_class_method(program, class_id, &contract.name) {
            None => errors.push(SemanticError::class_missing_interface_method(
                class_name,
                iface_name,
                &contract.name,
                class_span,
            )),
            Some(func) if !signature_matches(contract, func) => {
                errors.push(SemanticError::interface_method_signature_mismatch(
                    class_name,
                    iface_name,
                    &contract.name,
                    func.span,
                ))
            }
            Some(_) => {}
        }
    }
}

/// Find the most-derived `HirFunction` named `method` reachable on
/// `class_id` through its `base` chain, or `None` if no class in the
/// chain declares it.
fn resolve_class_method<'p>(
    program: &'p HirProgram,
    class_id: TypeId,
    method: &str,
) -> Option<&'p HirFunction> {
    program.base_chain(class_id).find_map(|c| {
        let HirTypeDef::Class { methods, .. } = program.type_def(c) else {
            return None;
        };
        methods
            .iter()
            .map(|&fid| program.function(fid))
            .find(|f| simple_method_name(f) == method)
    })
}

/// Simple method name (`"read"`) from a mangled function name
/// (`"Mem.read"`). Falls back to the whole name when no separator is
/// present.
fn simple_method_name(f: &HirFunction) -> &str {
    match f.name.rsplit_once(LLVM_SEP) {
        Some((_, m)) => m,
        None => &f.name,
    }
}

/// Does the class method `func` honour the interface `contract`? The
/// class method carries an implicit `self` at `params[0]`; the contract
/// declares only the user-visible params. Compatibility is exact on the
/// user-visible param types and the return type — the same identity
/// rule the abstract-override check uses.
fn signature_matches(contract: &HirInterfaceMethod, func: &HirFunction) -> bool {
    // Static class methods carry no `self`; instance methods do. The
    // contract never lists `self`, so skip it on instance methods only.
    let skip = if func.kind.is_static_method() { 0 } else { 1 };
    let user_params: Vec<&HirType> = func.params.iter().skip(skip).map(|p| &p.ty).collect();
    if user_params.len() != contract.params.len() {
        return false;
    }
    if user_params
        .iter()
        .zip(contract.params.iter())
        .any(|(got, want)| **got != want.ty)
    {
        return false;
    }
    func.return_type == contract.return_type
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::ErrorCode;
    use axle_diagnostics::Span;
    use axle_hir::{FunctionId, HirBlock, HirInterfaceMethod, HirParameter, HirType, TypeId};

    fn sp() -> Span {
        Span::new(0, 1)
    }

    fn method_fn(class: &str, method: &str, params: Vec<HirType>, ret: HirType) -> HirFunction {
        let self_param = HirParameter {
            id: axle_hir::ParamId::new(0),
            name: "this".into(),
            ty: HirType::User(TypeId::new(0)),
            ownership: Default::default(),
            span: sp(),
            slot_class: Default::default(),
            abi_attrs: Default::default(),
        };
        let rest: Vec<HirParameter> = params
            .into_iter()
            .enumerate()
            .map(|(i, ty)| HirParameter {
                id: axle_hir::ParamId::new((i + 1) as u32),
                name: format!("p{i}"),
                ty,
                ownership: Default::default(),
                span: sp(),
                slot_class: Default::default(),
                abi_attrs: Default::default(),
            })
            .collect();
        HirFunction {
            name: axle_hir::naming::llvm_name(class, method),
            params: std::iter::once(self_param).chain(rest).collect(),
            return_type: ret,
            body: HirBlock::empty(sp()),
            ..Default::default()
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

    fn iface(name: &str, methods: Vec<HirInterfaceMethod>) -> HirTypeDef {
        HirTypeDef::Interface {
            name: name.into(),
            methods,
            extends: Vec::new(),
            span: sp(),
        }
    }

    fn contract(name: &str, params: Vec<HirType>, ret: HirType) -> HirInterfaceMethod {
        HirInterfaceMethod {
            name: name.into(),
            params: params
                .into_iter()
                .map(|ty| HirParameter {
                    id: axle_hir::ParamId::new(0),
                    name: "p".into(),
                    ty,
                    ownership: Default::default(),
                    span: sp(),
                    slot_class: Default::default(),
                    abi_attrs: Default::default(),
                })
                .collect(),
            return_type: ret,
            throws: Vec::new(),
            span: sp(),
        }
    }

    fn codes(errors: &[SemanticError]) -> Vec<ErrorCode> {
        errors.iter().map(|e| e.code).collect()
    }

    #[test]
    fn test_class_missing_interface_method_emits_e0026() {
        let mut p = HirProgram::new();
        let reader = p.push_type(iface(
            "Reader",
            vec![contract("read", vec![], HirType::I32)],
        ));
        // Class implements Reader but provides no `read`.
        p.push_type(class("Mem", false, vec![reader], vec![]));
        let mut errors = Vec::new();
        check(&p, &mut errors);
        assert_eq!(codes(&errors), vec![ErrorCode::E0026], "{:?}", errors);
    }

    #[test]
    fn test_class_with_matching_method_is_clean() {
        let mut p = HirProgram::new();
        let reader = p.push_type(iface(
            "Reader",
            vec![contract("read", vec![], HirType::I32)],
        ));
        let read = p.push_function(method_fn("Mem", "read", vec![], HirType::I32));
        p.push_type(class("Mem", false, vec![reader], vec![read]));
        let mut errors = Vec::new();
        check(&p, &mut errors);
        assert!(errors.is_empty(), "{:?}", errors);
    }

    #[test]
    fn test_class_with_wrong_return_emits_e0029() {
        let mut p = HirProgram::new();
        let reader = p.push_type(iface(
            "Reader",
            vec![contract("read", vec![], HirType::I32)],
        ));
        // Same name, wrong return type (i64 vs i32).
        let read = p.push_function(method_fn("Mem", "read", vec![], HirType::I64));
        p.push_type(class("Mem", false, vec![reader], vec![read]));
        let mut errors = Vec::new();
        check(&p, &mut errors);
        assert_eq!(codes(&errors), vec![ErrorCode::E0029], "{:?}", errors);
    }

    /// A wide interface closure (`Combined extends A, B, C, …` with many
    /// direct parents) must be fully collected: a class implementing
    /// `Combined` that omits a method declared on the *last* parent still
    /// fires E0026. The earlier pop-counter cap could truncate such a wide
    /// closure and silently miss the contract method.
    #[test]
    fn test_wide_interface_closure_is_fully_checked() {
        let mut p = HirProgram::new();
        // Build more direct parents than the old `MAX_INHERITANCE_DEPTH`
        // pop budget would have tolerated, each declaring one method.
        let count = axle_common::limits::MAX_INHERITANCE_DEPTH + 4;
        let mut parents = Vec::new();
        for i in 0..count {
            let m = contract(&format!("m{i}"), vec![], HirType::I32);
            parents.push(p.push_type(iface(&format!("I{i}"), vec![m])));
        }
        // `Combined` extends every parent directly (wide, depth 1).
        let combined = p.push_type(HirTypeDef::Interface {
            name: "Combined".into(),
            methods: Vec::new(),
            extends: parents,
            span: sp(),
        });
        // The class implements only the FIRST parent's method, leaving the
        // rest missing — one E0026 per uncovered parent contract.
        let m0 = p.push_function(method_fn("Mem", "m0", vec![], HirType::I32));
        p.push_type(class("Mem", false, vec![combined], vec![m0]));
        let mut errors = Vec::new();
        check(&p, &mut errors);
        // Every parent except the implemented `m0` must surface a miss —
        // proving the closure reached the last (widest) parent.
        let missing = codes(&errors)
            .iter()
            .filter(|c| **c == ErrorCode::E0026)
            .count();
        assert_eq!(missing, count - 1, "{:?}", errors);
    }

    #[test]
    fn test_abstract_class_is_exempt() {
        let mut p = HirProgram::new();
        let reader = p.push_type(iface(
            "Reader",
            vec![contract("read", vec![], HirType::I32)],
        ));
        // Abstract class may leave the interface method unimplemented.
        p.push_type(class("Base", true, vec![reader], vec![]));
        let mut errors = Vec::new();
        check(&p, &mut errors);
        assert!(errors.is_empty(), "{:?}", errors);
    }
}
