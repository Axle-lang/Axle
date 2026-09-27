//! Trait-conformance enforcement — `E0026`, `E0029`.
//!
//! A `class C implements I` promises a concrete body for every method
//! `I` (and every trait `I` transitively `extends`) declares. Axle
//! has no virtual dispatch, so the promise is a compile-time
//! obligation: a call through an `I`-typed receiver
//! ([`HirCallTarget::TraitMethod`]) selects the class body by RTTI,
//! and a missing or mis-typed body would dispatch to nothing.
//!
//! This pass walks each class and, for every trait method in its
//! `implements` closure:
//!
//! - **E0026** — the class (or a base) provides no method of that name.
//! - **E0029** — a same-named method exists but its parameter types or
//!   return type do not match the contract.
//!
use axle_hir::program::collect_trait_closure;
use axle_hir::{HirFunction, HirProgram, HirTraitMethod, HirType, HirTypeDef, TypeId};

use super::exception_check::{thrown_name_chain, type_name};
use crate::error::SemanticError;

/// Run the trait-conformance checks over `program`.
pub(crate) fn check(program: &HirProgram, errors: &mut Vec<SemanticError>) {
    for (id, def) in &program.types {
        // Exceptions ride the same loop as classes so the throwable-with-trait
        // rejection (E0609) below still fires on an `exception Foo : SomeTrait`;
        // a trait-less exception falls straight through (empty closure, no-op).
        let (HirTypeDef::Class {
            name: class_name,
            traits,
            span: class_span,
            ..
        }
        | HirTypeDef::Exception {
            name: class_name,
            traits,
            span: class_span,
            ..
        }) = def
        else {
            continue;
        };
        // A synthesised stdlib class (e.g. `FileInputStream` materialised
        // from `stdlib_meta.bin`) exposes body-less `extern "C"` methods whose
        // names are the FFI link symbols, not the dotted `Class.method`
        // form `resolve_class_method` matches on — so the lookup below
        // would spuriously report every contract method missing. Its
        // conformance was already verified when the stdlib itself compiled
        // (local trait + real bodies). Skip it; a *user* class that
        // implements a stdlib trait carries real dotted-name bodies and
        // is still checked.
        if is_synthesized_stdlib_class(program, *id) {
            continue;
        }
        // A throwable class dispatches by name and stores its `__type_id`
        // tag in a trailing slot (the fixed `ExceptionPayload` ABI), while
        // trait dispatch reads the tag from the leading header slot. Letting
        // an exception implement a trait would make a trait call misread its
        // first user field as the type tag — a silent miscompile. Reject the
        // combination outright (and skip conformance, which is moot).
        if !traits.is_empty() && program.class_is_throwable(*id) {
            for &i in traits {
                errors.push(SemanticError::throwable_implements_trait(
                    class_name,
                    trait_name_of(program, i),
                    *class_span,
                ));
            }
            continue;
        }
        // The full implements closure over the *whole base chain*: each
        // trait this class or any base implements, plus everything those
        // traits `extends`. A subclass inherits its bases' contracts, and
        // `trait_dispatch_rows` builds a `(trait, subclass)` row for every one of
        // them keyed on the subclass's own `__type_id` — so an inherited
        // contract whose method the subclass *overrides* with an
        // incompatible signature must be re-verified here, or the row points
        // at a body that disagrees with the contract the caller sees (an ABI
        // miscompile with no diagnostic). The closure is the shared
        // `HirProgram::implemented_trait_closure` query the vtable build also
        // iterates, so the two take the contract over an identical set.
        for iface in program.implemented_trait_closure(*id) {
            check_type_against_trait(program, *id, class_name, *class_span, iface, errors);
        }
    }
    // A struct / enum is a value type: it carries no base chain and reaches a
    // trait-typed slot by being boxed (`hir_builder::…::trait_box`), whose
    // shims tail-call the type's inherent methods. Conformance is the same
    // compile-time obligation as for a class — every contract method must
    // resolve to a matching inherent body (or a grafted default) — so each
    // value-type implementer is checked over its own implements closure.
    for (id, def) in &program.types {
        let (name, span) = match def {
            HirTypeDef::Struct { name, span, .. } | HirTypeDef::Enum { name, span, .. } => {
                (name, *span)
            }
            _ => continue,
        };
        for iface in program.value_type_trait_closure(*id) {
            check_type_against_trait(program, *id, name, span, iface, errors);
        }
    }
}

/// Whether `class_id` was synthesised from stdlib metadata rather than
/// declared in this compilation unit — read off
/// [`ClassOrigin`](axle_hir::ClassOrigin), which the synthesising pass stamps
/// at the moment it creates the class.
///
/// The origin is read, never inferred from a method's spelling: a synthesised
/// stdlib method keeps its source name and carries its FFI symbol in
/// `link_symbol`, so nothing about a name distinguishes one from a locally
/// declared method.
fn is_synthesized_stdlib_class(program: &HirProgram, class_id: TypeId) -> bool {
    program
        .type_def(class_id)
        .class_facts()
        .is_some_and(|f| f.origin.is_stdlib_synthesized())
}

/// Check that concrete type `type_id` (a class, struct, or enum) provides a
/// matching body for every method declared by `iface`.
fn check_type_against_trait(
    program: &HirProgram,
    type_id: TypeId,
    type_name: &str,
    type_span: axle_diagnostics::Span,
    iface: TypeId,
    errors: &mut Vec<SemanticError>,
) {
    let HirTypeDef::Trait {
        name: iface_name,
        methods,
        ..
    } = program.type_def(iface)
    else {
        return;
    };
    for contract in methods {
        match resolve_type_method(program, type_id, &contract.name) {
            // A method the type omits but the trait supplies a default for
            // is satisfied: lowering grafts the default body onto it.
            None if contract.has_default => {}
            None => errors.push(SemanticError::class_missing_trait_method(
                type_name,
                iface_name,
                &contract.name,
                type_span,
            )),
            Some(func) if !signature_matches(contract, func, iface, type_id) => {
                errors.push(SemanticError::trait_method_signature_mismatch(
                    type_name,
                    iface_name,
                    &contract.name,
                    func.span,
                ))
            }
            Some(func) if !impl_throws_within_contract(program, func, contract) => {
                errors.push(SemanticError::impl_throws_beyond_contract(
                    type_name,
                    iface_name,
                    &contract.name,
                    func.span,
                ))
            }
            Some(_) => {}
        }
    }
}

/// Every exception the implementing method declares must be covered by the
/// trait contract's `throws` set — an implementer may not throw more than it
/// promised.
///
/// Comparison is **by name** (plus the name-based subclass chain), never by
/// `TypeId`: a stdlib trait synthesised from `stdlib_meta.bin` /
/// `runtime_meta.bin` resolves its `throws` names to fresh `TypeId`s
/// distinct from the ones the implementing class resolves, so a `TypeId`
/// comparison would spuriously reject every conforming stdlib impl. Reuses
/// `exception_check`'s name-chain primitives so the rule stays identical to the
/// call-site throws check.
///
/// **Every** declared throw is constrained. A call through a trait-typed
/// receiver sees the contract's `!` set and nothing else, so an implementation
/// that can raise outside it hands the caller an exception no `catch` was
/// written for.
///
/// **Both sides fail towards accepting**, and the two need saying separately.
/// An implementation throw whose class name does not resolve yields an empty
/// chain and is skipped. A *contract* is judged only when **every** term in it
/// resolves: a term this compilation cannot read is not a term that permits
/// nothing, and the set is the whole permission — one unreadable name out of
/// three still narrows the contract to the two that were read, and rejects a
/// conforming implementer of the third. `filter_map` is what hides that: the
/// drop is silent and only the length says it happened, which is why the guard
/// compares lengths rather than testing emptiness.
fn impl_throws_within_contract(
    program: &HirProgram,
    func: &HirFunction,
    contract: &HirTraitMethod,
) -> bool {
    let contract_names: Vec<String> = contract
        .throws
        .iter()
        .filter_map(|t| type_name(program, t))
        .collect();
    if contract_names.len() != contract.throws.len() {
        return true;
    }
    func.throws.iter().all(|thrown| {
        let chain = thrown_name_chain(program, thrown);
        chain.is_empty() || contract_names.iter().any(|c| chain.contains(c))
    })
}

/// How strict a structural-conformance scan is about a contract method the
/// class omits while the trait supplies a default body.
enum Conformance {
    /// A defaulted-but-omitted method is satisfied (lowering grafts the
    /// default). The predicate used by trait-bound checking.
    Structural,
    /// Every contract slot must resolve to a real class body — a
    /// defaulted-but-omitted method does NOT satisfy.
    Complete,
}

/// Core scan shared by [`class_satisfies_trait`] and
/// [`class_provides_all_trait_methods`]: every method in `iface_id`'s closure
/// must resolve to a class body whose signature matches the contract; `mode`
/// decides whether a defaulted-but-omitted method is accepted.
fn class_conforms(
    program: &HirProgram,
    class_id: TypeId,
    iface_id: TypeId,
    mode: Conformance,
) -> bool {
    let mut ifaces: Vec<TypeId> = Vec::new();
    collect_trait_closure(program, iface_id, &mut ifaces);
    for iface in ifaces {
        let HirTypeDef::Trait { methods, .. } = program.type_def(iface) else {
            continue;
        };
        for contract in methods {
            match resolve_class_method(program, class_id, &contract.name) {
                Some(func) if signature_matches(contract, func, iface, class_id) => {}
                None if matches!(mode, Conformance::Structural) && contract.has_default => {}
                _ => return false,
            }
        }
    }
    true
}

/// `true` when concrete class `class_id` structurally provides a matching
/// body (name + signature) for every method in `iface_id`'s closure —
/// the **structural conformance** predicate. Used by trait-bound checking
/// so a class satisfies `<T: Trait>` by shape, with no explicit
/// `implements`. A marker trait (no methods) is satisfied by any class.
pub(crate) fn class_satisfies_trait(
    program: &HirProgram,
    class_id: TypeId,
    iface_id: TypeId,
) -> bool {
    class_conforms(program, class_id, iface_id, Conformance::Structural)
}

/// `true` when concrete class `class_id` provides a **real body** for every
/// method in `iface_id`'s closure — strictly stronger than
/// [`class_satisfies_trait`], which also accepts a method the class omits
/// when the trait supplies a default. Used by the generic-bound path to
/// decide whether a structurally-conforming class can be grafted an implicit
/// `implements`: only a class that resolves every contract slot to its own
/// body yields a complete `(trait, class)` vtable row, since the default-graft
/// (`trait_default_impls`) is keyed on *declared* implementers and would not
/// fill an omitted slot for a structural one.
pub(crate) fn class_provides_all_trait_methods(
    program: &HirProgram,
    class_id: TypeId,
    iface_id: TypeId,
) -> bool {
    class_conforms(program, class_id, iface_id, Conformance::Complete)
}

/// The declared name of trait `iface`, or `""` when the id is not a
/// trait (the conformance pass only ever passes real trait ids here).
fn trait_name_of(program: &HirProgram, iface: TypeId) -> &str {
    match program.type_def(iface) {
        HirTypeDef::Trait { name, .. } => name,
        _ => "",
    }
}

/// Find the most-derived `HirFunction` named `method` reachable on
/// `class_id` through its `base` chain, or `None` if no class in the
/// chain declares it. Thin wrapper over the shared
/// [`HirProgram::resolve_class_method_fid`] query so conformance and the
/// vtable build resolve a contract slot identically — a name-form
/// divergence here would raise a false E0026 against a class the vtable
/// still gives a complete dispatch row.
pub(crate) fn resolve_class_method<'p>(
    program: &'p HirProgram,
    class_id: TypeId,
    method: &str,
) -> Option<&'p HirFunction> {
    program
        .resolve_class_method_fid(class_id, method)
        .map(|fid| program.function(fid))
}

/// Resolve `method` on any concrete implementer `type_id` — a class (through
/// its base chain), a struct / enum (its inherent `methods`), or a grafted
/// trait default. The class and value-type resolvers are mutually exclusive by
/// type kind, so the fallback chain resolves each exactly as the vtable / box
/// build does, keeping conformance and dispatch over one resolution.
fn resolve_type_method<'p>(
    program: &'p HirProgram,
    type_id: TypeId,
    method: &str,
) -> Option<&'p HirFunction> {
    program
        .resolve_class_method_fid(type_id, method)
        .or_else(|| program.resolve_value_method_fid(type_id, method))
        .or_else(|| program.trait_default_impl_for(type_id, method))
        .map(|fid| program.function(fid))
}

/// Number of leading `self`-receiver slots an instance method carries
/// before its user-visible parameters (a static method carries none).
const SELF_PARAM_SLOTS: usize = 1;

/// Does the class method `func` honour the `iface`-declared trait
/// `contract`? The class method carries an implicit `self` at `params[0]`;
/// the contract declares only the user-visible params.
///
/// Matching is **invariant** modulo `Self`: exact equality on every user
/// param type and on the return type, except that a contract slot naming
/// the trait itself (`Self`, which a trait resolves to as `User(iface_id)`)
/// is honoured by the implementing class's own reference type
/// (`HeapOwned(User(class_id))`). Invariance is intentional, not a missing
/// subtype check: Axle dispatches a trait call by selecting the class body
/// directly (no thunk), so a covariant return or contravariant param would
/// need a bridging shim codegen does not emit. The `Self` relaxation is not
/// variance — it rewrites the contract's `Self` to the one concrete type the
/// body is selected for, keeping the selected body ABI-identical to the
/// contract the caller sees.
fn signature_matches(
    contract: &HirTraitMethod,
    func: &HirFunction,
    iface_id: TypeId,
    class_id: TypeId,
) -> bool {
    // A trait method dispatches on a receiver, so its implementer must be an
    // instance method carrying a leading `self`. A static class method has no
    // receiver slot: were it selected as the dispatch body, the call-site's
    // prepended receiver would have no parameter to land in — an arity/ABI
    // mismatch. A static method therefore never satisfies an instance contract.
    if func.kind.is_static_method() {
        return false;
    }
    let user_params: Vec<&HirType> = func
        .params
        .iter()
        .skip(SELF_PARAM_SLOTS)
        .map(|p| &p.ty)
        .collect();
    if user_params.len() != contract.params.len() {
        return false;
    }
    let self_ty = HirType::HeapOwned(Box::new(HirType::User(class_id)));
    let params_ok = user_params
        .iter()
        .zip(contract.params.iter())
        .all(|(got, want)| slot_matches(&want.ty, got, iface_id, &self_ty));
    params_ok && slot_matches(&contract.return_type, &func.return_type, iface_id, &self_ty)
}

/// A class slot `got` honours a contract slot `want` when it equals it
/// verbatim — a genuine trait-typed param the class also wrote as the trait —
/// or equals it after rewriting `Self` (`User(iface_id)`) to the concrete
/// class type. The verbatim branch is what keeps an existing trait whose
/// method really takes another trait (`Collection.addAll(Collection)`) matched
/// normally: only the trait *currently being verified* is the `Self` to remap.
fn slot_matches(want: &HirType, got: &HirType, iface_id: TypeId, self_ty: &HirType) -> bool {
    got == want || *got == subst_self(want, iface_id, self_ty)
}

/// Rewrite every `User(iface_id)` leaf in `ty` to `self_ty` (the concrete
/// implementing class's reference type), descending through the type
/// wrappers a contract slot can carry. Any other `User` — a sibling trait,
/// a class — is left untouched.
fn subst_self(ty: &HirType, iface_id: TypeId, self_ty: &HirType) -> HirType {
    let rec = |inner: &HirType| Box::new(subst_self(inner, iface_id, self_ty));
    match ty {
        HirType::User(id) if *id == iface_id => self_ty.clone(),
        HirType::ArenaRef(inner, arena) => HirType::ArenaRef(rec(inner), *arena),
        HirType::HeapOwned(inner) => HirType::HeapOwned(rec(inner)),
        HirType::HeapShared(inner) => HirType::HeapShared(rec(inner)),
        HirType::HeapWeak(inner) => HirType::HeapWeak(rec(inner)),
        HirType::Borrow(inner) => HirType::Borrow(rec(inner)),
        HirType::Nullable(inner) => HirType::Nullable(rec(inner)),
        HirType::Task(inner) => HirType::Task(rec(inner)),
        HirType::Future(inner) => HirType::Future(rec(inner)),
        HirType::Range(inner) => HirType::Range(rec(inner)),
        HirType::Ptr(Some(inner)) => HirType::Ptr(Some(rec(inner))),
        HirType::Array { elem, size } => HirType::Array {
            elem: rec(elem),
            size: *size,
        },
        HirType::Tuple(parts) => {
            HirType::Tuple(parts.map_elems(|p| subst_self(p, iface_id, self_ty)))
        }
        other => other.clone(),
    }
}

#[cfg(test)]
mod tests {
    use std::iter;

    use axle_common::limits;
    use axle_diagnostics::Span;
    use axle_hir::{
        naming, FunctionId, HirBlock, HirParameter, HirTraitMethod, HirType, ParamId, TypeId,
    };

    use super::*;
    use crate::error::ErrorCode;

    fn sp() -> Span {
        Span::new(0, 1)
    }

    fn method_fn(class: &str, method: &str, params: Vec<HirType>, ret: HirType) -> HirFunction {
        let self_param = HirParameter {
            id: ParamId::new(0),
            name: "self".into(),
            ty: HirType::User(TypeId::new(0)),
            ownership: Default::default(),
            span: sp(),
            slot_class: Default::default(),
            abi_attrs: Default::default(),
            container_move: Default::default(),
            rc_convention: Default::default(),
            nullability: Default::default(),
        };
        let rest: Vec<HirParameter> = params
            .into_iter()
            .enumerate()
            .map(|(i, ty)| HirParameter {
                id: ParamId::new((i + 1) as u32),
                name: format!("p{i}"),
                ty,
                ownership: Default::default(),
                span: sp(),
                slot_class: Default::default(),
                abi_attrs: Default::default(),
                container_move: Default::default(),
                rc_convention: Default::default(),
                nullability: Default::default(),
            })
            .collect();
        HirFunction {
            name: naming::llvm_name(class, method),
            params: iter::once(self_param).chain(rest).collect(),
            return_type: ret,
            body: HirBlock::empty(sp()),
            ..Default::default()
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

    fn iface(name: &str, methods: Vec<HirTraitMethod>) -> HirTypeDef {
        HirTypeDef::Trait {
            name: name.into(),
            methods,
            extends: Vec::new(),
            span: sp(),
        }
    }

    fn contract(name: &str, params: Vec<HirType>, ret: HirType) -> HirTraitMethod {
        HirTraitMethod {
            name: name.into(),
            params: params
                .into_iter()
                .map(|ty| HirParameter {
                    id: ParamId::new(0),
                    name: "p".into(),
                    ty,
                    ownership: Default::default(),
                    span: sp(),
                    slot_class: Default::default(),
                    abi_attrs: Default::default(),
                    container_move: Default::default(),
                    rc_convention: Default::default(),
                    nullability: Default::default(),
                })
                .collect(),
            return_type: ret,
            throws: Vec::new(),
            span: sp(),
            has_default: false,
        }
    }

    fn codes(errors: &[SemanticError]) -> Vec<ErrorCode> {
        errors.iter().map(|e| e.code).collect()
    }

    #[test]
    fn test_class_missing_trait_method_emits_e0026() {
        let mut p = HirProgram::new();
        let reader = p.push_type(iface(
            "Reader",
            vec![contract("read", vec![], HirType::I32)],
        ));
        // Class implements Reader but provides no `read`.
        p.push_type(class("Mem", vec![reader], vec![]));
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
        p.push_type(class("Mem", vec![reader], vec![read]));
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
        p.push_type(class("Mem", vec![reader], vec![read]));
        let mut errors = Vec::new();
        check(&p, &mut errors);
        assert_eq!(codes(&errors), vec![ErrorCode::E0029], "{:?}", errors);
    }

    #[test]
    fn test_throwable_class_implementing_trait_emits_e0609() {
        let mut p = HirProgram::new();
        let greet = p.push_type(iface(
            "Greet",
            vec![contract("greet", vec![], HirType::I32)],
        ));
        // An `exception` that provides the body but implements a trait must
        // be rejected outright — the trailing-tag layout means a trait call
        // would misread its first user field as the RTTI tag.
        let greet_fn = p.push_function(method_fn("Boom", "greet", vec![], HirType::I32));
        p.push_type(exc("Boom", vec![greet], vec![greet_fn]));
        let mut errors = Vec::new();
        check(&p, &mut errors);
        assert_eq!(codes(&errors), vec![ErrorCode::E0609], "{:?}", errors);
    }

    fn exc(name: &str, traits: Vec<TypeId>, methods: Vec<FunctionId>) -> HirTypeDef {
        HirTypeDef::Exception {
            name: name.into(),
            base: None,
            traits,
            fields: Vec::new(),
            methods,
            span: sp(),
        }
    }

    /// A wide trait closure (`Combined extends A, B, C, …` with many
    /// direct parents) must be fully collected: a class implementing
    /// `Combined` that omits a method declared on the *last* parent still
    /// fires E0026. The closure traversal is unbounded in width, so a
    /// contract method on any parent is reached however many siblings precede
    /// it.
    #[test]
    fn test_wide_trait_closure_is_fully_checked() {
        let mut p = HirProgram::new();
        // More direct parents than `MAX_INHERITANCE_DEPTH` (a *depth* cap that
        // must not bound the closure's *width*), each declaring one method.
        // Any margin ≥ 1 exercises the "width exceeds the depth cap" case;
        // 4 gives a comfortable buffer without inflating the fixture.
        const WIDTH_MARGIN: usize = 4;
        let count = limits::MAX_INHERITANCE_DEPTH + WIDTH_MARGIN;
        let mut parents = Vec::new();
        for i in 0..count {
            let m = contract(&format!("m{i}"), vec![], HirType::I32);
            parents.push(p.push_type(iface(&format!("I{i}"), vec![m])));
        }
        // `Combined` extends every parent directly (wide, depth 1).
        let combined = p.push_type(HirTypeDef::Trait {
            name: "Combined".into(),
            methods: Vec::new(),
            extends: parents,
            span: sp(),
        });
        // The class implements only the FIRST parent's method, leaving the
        // rest missing — one E0026 per uncovered parent contract.
        let m0 = p.push_function(method_fn("Mem", "m0", vec![], HirType::I32));
        p.push_type(class("Mem", vec![combined], vec![m0]));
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

    /// A parameter-type mismatch (not just a return-type one) is caught:
    /// `signature_matches` zips every user param against the contract, so
    /// a single wrong slot anywhere in the list must fail the match.
    #[test]
    fn test_class_with_wrong_param_type_emits_e0029() {
        let mut p = HirProgram::new();
        let reader = p.push_type(iface(
            "Reader",
            vec![contract("read", vec![HirType::I32], HirType::I32)],
        ));
        // Same name, same arity, wrong param type (string vs i32).
        let read = p.push_function(method_fn(
            "Mem",
            "read",
            vec![HirType::String],
            HirType::I32,
        ));
        p.push_type(class("Mem", vec![reader], vec![read]));
        let mut errors = Vec::new();
        check(&p, &mut errors);
        assert_eq!(codes(&errors), vec![ErrorCode::E0029], "{:?}", errors);
    }

    /// A contract method the class omits, but for which the trait supplies
    /// a default body (`has_default: true`), is satisfied without a
    /// diagnostic — lowering grafts the default (`trait_default_impls`),
    /// so conformance must not double-report a method it will inherit.
    #[test]
    fn test_class_omits_defaulted_method_is_clean() {
        let mut p = HirProgram::new();
        let mut describe = contract("describe", vec![], HirType::I32);
        describe.has_default = true;
        let area = p.push_type(iface("Area", vec![describe]));
        // The class provides no `describe` at all.
        p.push_type(class("Shape", vec![area], vec![]));
        let mut errors = Vec::new();
        check(&p, &mut errors);
        assert!(
            errors.is_empty(),
            "a defaulted-but-omitted method must not fire E0026: {:?}",
            errors
        );
    }

    /// The `Self` relaxation: a contract slot naming the trait itself
    /// (`Self`, i.e. `User(iface_id)`) is honoured by the implementing
    /// class's own `HeapOwned<User(class_id)>` reference type — not a
    /// literal type match. Without this, every trait method that returns
    /// or accepts `Self` would spuriously fail conformance on every
    /// implementer.
    #[test]
    fn test_self_typed_contract_slot_matches_implementing_class_reference() {
        let mut p = HirProgram::new();
        // `push_type` assigns ids in push order (0-based, no gaps), so the
        // *next* id is predictable from the current length — used to build
        // the `class_id`-referencing method body before the class itself
        // is pushed, with no post-hoc patching.
        let iface_id = TypeId::new(p.types.len() as u32);
        let class_id = TypeId::new(iface_id.0 + 1);
        // `clone(self) : Self` — `Self` resolves to `User(iface_id)` on
        // the trait contract.
        let self_contract = contract("clone", vec![], HirType::User(iface_id));
        p.push_type(iface("Cloneable", vec![self_contract]));
        // The implementer's own `clone` really returns `HeapOwned<Widget>`.
        let clone_fn = p.push_function(method_fn(
            "Widget",
            "clone",
            vec![],
            HirType::HeapOwned(Box::new(HirType::User(class_id))),
        ));
        let pushed_class_id = p.push_type(class("Widget", vec![iface_id], vec![clone_fn]));
        assert_eq!(
            pushed_class_id, class_id,
            "fixture sanity: id prediction must hold"
        );
        let mut errors = Vec::new();
        check(&p, &mut errors);
        assert!(
            errors.is_empty(),
            "a `Self`-returning contract must match the implementer's own \
             reference type: {:?}",
            errors
        );
    }

    /// A class method that throws a checked exception the trait contract
    /// does not declare is rejected (E0029) — an implementer may not throw
    /// more than the contract promises.
    #[test]
    fn test_impl_throws_beyond_contract_emits_e0029() {
        let mut p = HirProgram::new();
        let reader = p.push_type(iface(
            "Reader",
            vec![contract("read", vec![], HirType::I32)],
        ));
        // A throwable the contract does not name. Every declared throw is
        // constrained, so the check engages on any exception class.
        let io_exc_id = p.push_type(HirTypeDef::Exception {
            name: "IOException".into(),
            base: None,
            traits: vec![],
            fields: vec![],
            methods: vec![],
            span: sp(),
        });
        assert!(
            !thrown_name_chain(&p, &HirType::User(io_exc_id)).is_empty(),
            "fixture sanity: the thrown type must resolve to a non-empty name chain"
        );
        let mut read_fn = method_fn("Mem", "read", vec![], HirType::I32);
        read_fn.throws = vec![HirType::User(io_exc_id)];
        let read = p.push_function(read_fn);
        p.push_type(class("Mem", vec![reader], vec![read]));
        let mut errors = Vec::new();
        check(&p, &mut errors);
        assert_eq!(codes(&errors), vec![ErrorCode::E0029], "{:?}", errors);
    }
}
