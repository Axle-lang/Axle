//! Structural trait conformance — whether a class provides a matching body for
//! every method a trait's closure declares.
//!
//! Entry: a program whose type table and trait edges are registered. Exit: a
//! yes or no, with no diagnostic. Read by the lowering, which admits a class
//! under a generic bound by shape, and by the conformance check, which reports
//! the slot that fails, so both read a signature one way.

use axle_hir_core::ids::TypeId;
use axle_hir_core::ty::HirType;

use crate::program::query::trait_queries::collect_trait_closure;
use crate::program::{HirFunction, HirParameter, HirProgram, HirTraitMethod, HirTypeDef};

/// Number of leading `self`-receiver slots an instance method carries
/// before its user-visible parameters (a static method carries none).
const SELF_PARAM_SLOTS: usize = 1;

/// A trait together with the type arguments the implementing class binds it to
/// — the pair a contract slot is read against. `args` is what the class wrote
/// for a trait it lists, and what the supertrait edges pass up for a trait it
/// reaches through one it lists ([`HirProgram::closure_args_of`]). It is empty
/// for a bare or non-generic edge, and for a trait no clause of the class reaches.
#[derive(Clone, Copy)]
pub struct TraitBinding<'a> {
    /// The trait whose contract is being verified — the `Self` to remap.
    pub id: TypeId,
    /// The arguments of the edge that lists the trait, in parameter order.
    pub args: &'a [HirType],
}

impl TraitBinding<'_> {
    /// Does the class method `func` honour the `iface`-declared trait
    /// `contract`? The class method carries an implicit `self` at `params[0]`;
    /// the contract declares only the user-visible params.
    ///
    /// Matching is **invariant** modulo `Self`: exact equality on every user
    /// param type, on how each is passed (by value or by address) and on the return type, except that a contract slot naming
    /// the trait itself (`Self`, which a trait resolves to as `User(iface_id)`)
    /// is honoured by the implementing class's own reference type
    /// (`HeapOwned(User(class_id))`). Invariance is intentional, not a missing
    /// subtype check: Axle dispatches a trait call by selecting the class body
    /// directly (no thunk), so a covariant return or contravariant param would
    /// need a bridging shim codegen does not emit. The `Self` relaxation is not
    /// variance — it rewrites the contract's `Self` to the one concrete type the
    /// body is selected for, keeping the selected body ABI-identical to the
    /// contract the caller sees.
    pub fn signature_matches(
        &self,
        contract: &HirTraitMethod,
        func: &HirFunction,
        class_id: TypeId,
    ) -> bool {
        // A trait method dispatches on a receiver, so its implementer must be an
        // instance method with a leading `self`; selecting a static method would leave
        // the call-site's prepended receiver no parameter to land in (an ABI mismatch).
        if func.kind.is_static_method() {
            return false;
        }
        // A trait contract is synchronous (the grammar has no `async` trait method).
        // An `async` body lowers to the resume ABI `i64 (ptr)` while the call site is
        // typed from the contract, so dynamic dispatch would hand the machine the
        // user's arguments.
        if func.is_async {
            return false;
        }
        let user_params: Vec<&HirParameter> = func.params.iter().skip(SELF_PARAM_SLOTS).collect();
        if user_params.len() != contract.params.len() {
            return false;
        }
        let self_ty = HirType::HeapOwned(Box::new(HirType::User(class_id)));
        // The contract's call hands each argument over in the way its own parameter
        // says, so a body that takes it another way — an address where the call
        // passes a value — would read a pointer out of an aggregate. And it hands
        // it over under the contract's ownership: a body that releases a borrow, or
        // keeps an `own` argument it was handed, breaks the caller's release plan.
        let params_ok = user_params
            .iter()
            .zip(contract.params.iter())
            .all(|(got, want)| {
                got.passing == want.passing
                    && got.ownership.honours(want.ownership)
                    && self.admits(&want.ty, &got.ty, &self_ty)
            });
        params_ok && self.admits(&contract.return_type, &func.return_type, &self_ty)
    }

    /// A class slot `got` honours a contract slot `want` when it equals it
    /// verbatim — a genuine trait-typed param the class also wrote as the trait —
    /// or equals it after binding the trait's own type parameters to the
    /// arguments the class wrote (`next : T` is `next : i32` for
    /// `: Iterator<i32>`) and rewriting `Self` (`User(self.id)`) to the concrete
    /// class type. The verbatim branch is what keeps an existing trait whose
    /// method really takes another trait (`Collection.addAll(Collection)`) matched
    /// normally: only the trait *currently being verified* is the `Self` to remap.
    ///
    /// The verbatim branch never applies to a slot naming a type parameter: the
    /// trait's `TypeParam(i)` and the class's own `TypeParam(i)` are different
    /// scopes, so equal indices say nothing.
    ///
    /// A slot naming a parameter the binding has no argument for is accepted
    /// unexamined: no scope can be compared by index, and deciding it that way
    /// accepts one class by coincidence and rejects its correct twin. That is the
    /// permissive side: a wrong implementation of such a trait goes unreported.
    fn admits(&self, want: &HirType, got: &HirType, self_ty: &HirType) -> bool {
        if !want.contains_type_param() && got == want {
            return true;
        }
        if want.names_unbound_type_param(self.args.len()) {
            return true;
        }
        let bound = want.with_type_params_bound(self.args);
        *got == bound.with_user_type_as(self.id, self_ty)
    }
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

impl HirProgram {
    /// Core scan shared by [`Self::class_satisfies_trait`] and
    /// [`Self::class_provides_all_trait_methods`]: every method in `iface_id`'s closure
    /// must resolve to a class body whose signature matches the contract; `mode`
    /// decides whether a defaulted-but-omitted method is accepted.
    fn class_conforms(&self, class_id: TypeId, iface_id: TypeId, mode: Conformance) -> bool {
        let mut ifaces: Vec<TypeId> = Vec::new();
        collect_trait_closure(self, iface_id, &mut ifaces);
        for iface in ifaces {
            let HirTypeDef::Trait { methods, .. } = self.type_def(iface) else {
                continue;
            };
            let args = self.closure_args_of(class_id, iface).unwrap_or_default();
            let binding = TraitBinding {
                id: iface,
                args: &args,
            };
            for contract in methods {
                let member = self
                    .trait_slot_member(class_id, iface, &contract.name)
                    .map(|fid| self.function(fid));
                match member {
                    Some(func) if binding.signature_matches(contract, func, class_id) => {}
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
    /// `implements`.
    ///
    /// A marker trait (no methods) is satisfied by any class.
    pub fn class_satisfies_trait(&self, class_id: TypeId, iface_id: TypeId) -> bool {
        self.class_conforms(class_id, iface_id, Conformance::Structural)
    }

    /// `true` when `class_id` provides a **real body** for every method in
    /// `iface_id`'s closure — stronger than [`Self::class_satisfies_trait`], which also
    /// accepts an omitted method the trait defaults.
    ///
    /// The generic-bound path uses it to decide whether a structurally conforming
    /// class can be grafted an implicit `implements`: `trait_default_impls` is
    /// keyed on *declared* implementers, so only a class with every slot bodied
    /// yields a complete vtable row.
    pub fn class_provides_all_trait_methods(&self, class_id: TypeId, iface_id: TypeId) -> bool {
        self.class_conforms(class_id, iface_id, Conformance::Complete)
    }
}
