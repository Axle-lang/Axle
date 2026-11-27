//! Object-orientation diagnostics — the static-access form (`E0027`),
//! the trait-conformance family (`E0026`, `E0029`, `E0030`), the
//! handle-class `share new` rejection (`E0031`), and the inheritance
//! graph guards (`E0032` cycle, `E0742` unavailable base layout, plus the
//! `E0001` `trait_extends_non_trait` supertype-shape check). A trait contract is
//! a compile-time obligation: Axle resolves method calls statically, so
//! a trait-typed receiver may only call methods the contract declares.
//! These factories turn each way of breaking those contracts into a
//! span'd, hinted diagnostic routed through the standard
//! `SemanticError::*` surface (CONV-008).

use crate::error::diag::def_error;
use crate::error::SemanticError;

impl SemanticError {
    def_error!(
        base_layout_unavailable(class: &str, base: &str) = E0742,
        "the fields of base class `{base}` are not available here, so `{class}` \
         cannot be laid out",
        hint = "Declare or import `{base}` before `{class}` extends it, and check \
                that the chain of base classes above `{class}` is neither circular \
                nor deeper than the compiler's inheritance limit. Laying `{class}` \
                out without its inherited fields would put every one of its own \
                fields at the wrong offset."
    );

    def_error!(
        class_in_implemented_list(name: &str, base: &str) = E0033,
        "`{base}` is a class, and the `:` list of `{name}` names the traits it implements",
        hint = "A base class is written with `extends`, before the traits: \
                `class {name} extends {base} : TraitA, TraitB`."
    );

    def_error!(
        trait_bound_not_satisfied(ty: &str, bound: &str) = E0601,
        "`{ty}` does not satisfy the trait bound `{bound}`",
        hint = "Make `{ty}` implement `{bound}` (e.g. `class {ty} : {bound} {{ ... }}`), \
                or relax the bound on the type parameter."
    );

    def_error!(
        impl_trait_not_in_this_crate(named: &str) = E0800,
        "`{named}` names no trait declared in this crate, so an `impl` block cannot give it",
        hint = "an `impl` block gives a trait of this crate to a type declared elsewhere. \
                Declare the trait here, or let the crate that declares it implement it."
    );

    def_error!(
        impl_generic_trait_unsupported(trait_name: &str) = E0780,
        "trait `{trait_name}` declares type parameters, so an impl block cannot give it yet",
        hint = "a generic trait's contract is written over its parameters, and a generic \
                bound does not bind its arguments yet. Apply the trait at the type site, \
                or drop the type parameter."
    );

    def_error!(
        impl_method_unknown(method: &str, target: &str, trait_name: &str) = E0781,
        "`{target}` names `{method}`, which trait `{trait_name}` does not declare",
        hint = "a method of an impl block answers a method the trait declares"
    );

    def_error!(
        impl_method_missing(method: &str, target: &str, trait_name: &str) = E0782,
        "`{target}` does not answer `{method}`, a required method of `{trait_name}`",
        hint = "write `{method}` in the block, or give it a default body in the trait"
    );

    def_error!(
        impl_duplicate(target: &str, trait_name: &str) = E0783,
        "`{target}` implements `{trait_name}` more than once",
        hint = "a type is equipped once: remove the extra impl block, or the \
                `: {trait_name}` clause it duplicates"
    );

    def_error!(
        impl_target_not_concrete(target: &str) = E0784,
        "`{target}` cannot carry an impl block",
        hint = "name a primitive, string, struct or enum — a class carries its own \
                `: Trait` clause"
    );

    def_error!(
        impl_target_declared_here(target: &str, trait_name: &str) = E0784,
        "`{target}` is declared in this crate, so it names its traits in its own header",
        hint = "write `{trait_name}` in the `:` list of `{target}` and its methods in its \
                body; an `impl` block is for a type declared elsewhere"
    );

    def_error!(
        impl_method_ambiguous(target: &str, method: &str, first: &str, second: &str) = E0785,
        "`{first}` and `{second}` both give `{target}` a method `{method}`, and this call \
         names neither",
        hint = "name the trait the call means: `{first}::{method}(value)`, or call through a \
                value typed by the trait"
    );

    def_error!(
        impl_method_duplicate(method: &str, target: &str, trait_name: &str) = E0786,
        "`{target}` answers `{method}` twice in the impl block of `{trait_name}`",
        hint = "keep one method per name"
    );

    def_error!(
        relies_on_structural_default(class: &str, trait_name: &str, method: &str) = E0606,
        "class `{class}` relies on trait `{trait_name}`'s default method \
         `{method}` through structural conformance",
        hint = "declare `: {trait_name}` on `{class}` to inherit the \
                default — a default body is only grafted for an explicit implementor"
    );

    def_error!(
        generic_owned_element_unsupported(ty: &str) = E0604,
        "generic collection element `{ty}` must be a value or primitive type",
        hint = "storing owned/heap-class elements in a generic collection is not yet \
                supported — use a value/primitive element type."
    );

    def_error!(
        trait_no_implementors(name: &str) = E0605,
        "trait `{name}` has no implementors and cannot be used as a value type",
        hint = "add a class that declares `: {name}`, or a primitive impl-block for it."
    );

    def_error!(
        match_type_unsupported(msg: &str) = E0602,
        "this `match type` arm is marked unsupported: {msg}",
        hint = "The selected type has no valid lowering here. Pass a type the \
                `match type` handles, or add a supported arm for it."
    );

    def_error!(
        cannot_infer_type_args(name: &str) = E0603,
        "cannot infer the type argument(s) of generic function `{name}` from its \
         arguments",
        hint = "Supply the type argument explicitly with a turbofish call \
                `{name}<Type>(…)`, or make each type parameter appear in a \
                parameter type so it can be inferred from a call argument."
    );

    def_error!(
        type_args_on_non_generic(name: &str) = E0608,
        "function `{name}` is not generic but is called with type arguments",
        hint = "Remove the `<…>` type arguments — only a generic function \
                `fn {name}<T>(…)` accepts them."
    );

    def_error!(
        static_access_via_dot(receiver: &str, method: &str) = E0027,
        "static member `{method}` on `{receiver}` must be reached with `::`, \
         not `.`",
        hint = "Write `{receiver}::{method}(...)`. The `.` operator is for \
                instance members; class / utility statics use the `::` path."
    );

    def_error!(
        class_missing_trait_method(class: &str, trait_name: &str, method: &str) = E0026,
        "class `{class}` claims to implement trait `{trait_name}` but does not \
         provide the method `{method}` that the trait requires",
        hint = "Add a concrete `fn {method}(...)` to `{class}` matching the \
                signature declared in trait `{trait_name}`."
    );

    def_error!(
        trait_default_not_carried(
            implementer: &str,
            trait_name: &str,
            method: &str,
            reason: &str,
        ) = E0026,
        "`{implementer}` omits `{method}` of trait `{trait_name}`, but the trait's \
         default body cannot be used in this crate: {reason}",
        hint = "Write `fn {method}(...)` in `{implementer}`, or reduce the default \
                body in `{trait_name}` to literals, `self`, its own parameters and \
                the methods and fields reached through them."
    );

    def_error!(
        trait_default_unavailable(implementer: &str, trait_name: &str, method: &str) = E0026,
        "`{implementer}` implements trait `{trait_name}` but has no body for \
         `{method}`: the trait's default was not applied to it",
        hint = "Write `fn {method}(...)` in `{implementer}`. A call through a \
                `{trait_name}`-typed value would otherwise reach no implementation."
    );

    def_error!(
        trait_method_signature_mismatch(class: &str, trait_name: &str, method: &str) = E0029,
        "method `{method}` on class `{class}` does not match the signature \
         declared by trait `{trait_name}`",
        hint = "Make the parameter types and return type of `{method}` on \
                `{class}` match the contract in trait `{trait_name}`."
    );

    def_error!(
        impl_throws_beyond_contract(class: &str, trait_name: &str, method: &str) = E0029,
        "method `{method}` on class `{class}` throws a checked exception not \
         declared by trait `{trait_name}`'s contract for `{method}`",
        hint = "An implementer may not throw more checked exceptions than the \
                trait declares — catch it inside `{method}`, or widen the \
                trait's `!` throws set for `{method}` to include it."
    );

    def_error!(
        throwable_implements_trait(class: &str, trait_name: &str) = E0609,
        "throwable class `{class}` cannot implement trait `{trait_name}` — an \
         exception class carries its runtime type tag in a different slot than \
         trait dispatch reads, so a trait call on it would misread its fields",
        hint = "Split the behaviour out: put the trait methods on a plain \
                (non-`Exception`) class, and keep `{class}` as the thrown type."
    );

    def_error!(
        handle_class_implements_trait(class: &str, trait_name: &str) = E0610,
        "trait `{trait_name}` is dispatched here and `{class}` implements it, \
         but `{class}` is a handle class — its instances are `i64` registry \
         indices owned by the native side, so they carry no runtime type tag \
         for the dispatch to read",
        hint = "Call the method on the concrete `{class}` type, or wrap it: a \
                plain class holding the handle in a field can implement \
                `{trait_name}` and delegate."
    );

    def_error!(
        trait_arity_mismatch(trait_name: &str, expected: usize, found: usize) = E0001,
        "type arguments of trait `{trait_name}`: it declares {expected}, the \
         class's `:` clause writes {found}",
        hint = "Write the trait with exactly the type arguments it declares — \
                `class C : Iterator<i32>` for `trait Iterator<T>`."
    );

    def_error!(
        method_not_in_trait_contract(trait_name: &str, method: &str) = E0030,
        "trait `{trait_name}` declares no method `{method}` — a value typed \
         as `{trait_name}` can only call methods in the trait contract",
        hint = "Add `{method}` to trait `{trait_name}`, or call it on a \
                value of the concrete class type instead."
    );

    def_error!(
        shared_handle_class_rejected(name: &str) = E0031,
        "`share new {name}(...)` is not supported — `{name}` is a stdlib handle \
         class (an `i64` registry handle), which cannot live inside a refcounted \
         `Shared<...>` header",
        hint = "Drop `share` (`new {name}(...)`), or share a user-defined class \
                instead."
    );

    def_error!(
        shared_wrap_handle_class(name: &str) = E0031,
        "`share` cannot take a `{name}` — `{name}` is a stdlib handle class \
         (an `i64` registry handle), which cannot live inside a refcounted \
         `Shared<...>` header",
        hint = "Pass the handle itself where it is needed, or wrap a user-defined \
                class that holds it."
    );

    def_error!(
        shared_transition_non_class(op: &str, found: &str) = E0039,
        "`{op}` moves an object across the `own` ↔ `Shared` boundary, \
         but the payload is `{found}` — a refcounted block holds an object's \
         fields behind its header, and `{found}` has no fields to copy",
        hint = "Share a class instance instead: `share new Foo(...)` \
                shares a fresh one, `unshare s` recovers one. A \
                primitive is copied by assignment and needs no refcount."
    );

    def_error!(
        ownership_verb_wrong_tier(verb: &str, found: &str, takes: &str) = E0039,
        "`{verb}` takes {takes}, but the operand is `{found}`",
        hint = "A value changes ownership tier one step at a time: `share` turns an \
                owned object into a `Shared<T>`, `unshare` turns it back, `downgrade` \
                makes a `Weak<T>` from a `Shared<T>`, and `upgrade` a `Shared<T>` \
                from a `Weak<T>`."
    );

    def_error!(
        shared_value_type(found: &str) = E0789,
        "`{found}` is a struct or an enum value, which has a single owner and cannot be shared",
        hint = "Declare it as a `class` to share it: `share` and `Shared<T>` hand one \
                object to several owners, and a `struct` or `enum` value is copied \
                at every assignment instead."
    );

    def_error!(
        float_hash_key(ty: &str, collection: &str) = E0790,
        "`{collection}` cannot be keyed by `{ty}`: a float is not a reliable key",
        hint = "`NaN != NaN` and a float's identity is its rounding, so a stored \
                key could never be found again. Key by an integer, or by a `string` \
                the value formats to; keep floats in an `ArrayList<{ty}>`."
    );

    def_error!(
        nullable_value_element(ty: &str, collection: &str) = E0791,
        "`{collection}` cannot hold `{ty}`: a stored null and an absent entry would be the same answer",
        hint = "A reader of the collection answers `T | null`, which for an element \
                that is already `T | null` over a struct or enum is ambiguous. Hold \
                the element itself and track presence with a separate `bool`, or \
                declare the element type as a `class`."
    );

    def_error!(
        plain_new_into_shared(name: &str) = E0034,
        "`new {name}(...)` allocates a plain owned object, but it is assigned to a \
         `Shared<{name}>` slot — a non-shared allocation carries no reference-count \
         header, so the runtime would read the strong/weak counts off unrelated \
         memory and corrupt the heap",
        hint = "Allocate it shared with `share new {name}(...)`, or share an \
                existing value with `share x`."
    );

    def_error!(
        inheritance_cycle(name: &str) = E0032,
        "class `{name}` is part of an inheritance cycle — following its base \
         chain reaches `{name}` again",
        hint = "A class may not subclass itself, directly or transitively. Break the \
                cycle so every base chain ends at a root class."
    );

    def_error!(
        inheritance_too_deep(name: &str, limit: usize) = E0032,
        "class `{name}` has a base chain the compiler stopped following after \
         {limit} steps — past that point it can neither reach a root class nor \
         rule out a cycle",
        hint = "Flatten the hierarchy, or compose instead of extending. Every \
                base-chain walk in the compiler is bounded by this limit, so a \
                chain that reaches it is not analysed past it."
    );

    def_error!(
        brace_init_on_class(name: &str) = E0741,
        "`{name} {{ ... }}` brace-initialisation is not allowed — `{name}` is a \
         class, not a struct; a class carries a runtime type tag and (for a \
         subclass) an inherited layout that brace-init cannot populate",
        hint = "Build the class with `new {name}(...)` so its constructor runs \
                and its type tag is set. Brace-init is only for plain `struct` \
                value types."
    );

    def_error!(
        struct_literal_missing_fields(name: &str, missing: &str) = E0743,
        "`{name} {{ ... }}` does not supply {missing} — a brace literal is the \
         whole value, and a field with no declared default is left as the slot \
         was zero-initialised: `0` for a number, and null for a `string`, an \
         array, or an object reference",
        hint = "Supply every field of `{name}`, give the optional ones a \
                default in the declaration (`f : T = …;`), or declare them \
                `T | null` so null is a value they can legally hold."
    );

    def_error!(
        struct_field_default_not_constant(name: &str, field: &str) = E0760,
        "the default for `{name}.{field}` is not a constant — a struct \
         default is evaluated at every literal that omits the field, in \
         that literal's scope, so one that reads a name or calls a \
         function means whatever it means *there* rather than what the \
         declaration says",
        hint = "Write a value the expression alone settles: a literal, \
                operators over literals, a `::` path such as \
                `Mode::On`, or a literal of another struct built from \
                those. If the value has to be computed, compute it in the \
                literal instead — `{name} {{ {field}: … }}`. A class field \
                keeps the freedom, because its default runs in the \
                constructor rather than at each site."
    );

    def_error!(
        struct_literal_duplicate_field(name: &str, field: &str) = E0744,
        "`{name} {{ ... }}` sets `{field}` twice — both writes reach the same \
         slot, so one value is discarded and which one survives is decided by \
         emission order, not by the source",
        hint = "Keep the value you meant and delete the other."
    );

    def_error!(
        struct_spread_type_mismatch(expected: &str, found: &str) = E0747,
        "`..base` in a `{expected} {{ ... }}` literal must supply a \
         `{expected}`, but the base has type `{found}`",
        hint = "The spread reads each unsupplied field out of the base by \
                slot, so two different structs have no correspondence to read \
                across. Spread a `{expected}`, or write the fields out."
    );

    def_error!(
        static_call_on_generic_template(class: &str, method: &str, params: &str) = E0759,
        "`{class}::{method}(…)` names a generic class with no type arguments \
         — `{class}` declares `<{params}>`, and only an instantiation has a \
         body to call",
        hint = "Call it through an instance of an instantiation \
                (`new {class}<T>(…).{method}(…)`), or make `{method}` a free \
                function if it does not depend on `<{params}>`."
    );

    def_error!(
        static_shadowed_by_instance_method(class: &str, method: &str, arity: usize) = E0758,
        "`{class}` declares both a `static fn {method}` and an instance \
         method `{method}`, each taking {arity} argument(s) — the static one \
         cannot be called",
        hint = "`{class}::{method}(…)` builds a receiver and calls the \
                instance method, and `x.{method}(…)` names it outright, so \
                the static body is unreachable. Rename one, or give them \
                different arities."
    );

    def_error!(
        trait_extends_non_trait(name: &str) = E0001,
        "trait supertype `{name}` is not a trait — a `trait` may only extend \
         other traits",
        hint = "Replace `{name}` with a trait, or model the relationship with \
                a class (`class … : {name}`) instead."
    );

    def_error!(
        ambiguous_constructor(class: &str, candidates: &str) = E0774,
        "`{class}(…)` is ambiguous — several constructors accept these \
         arguments: {candidates}",
        hint = "An argument the compiler would widen is assignable to every \
                candidate that accepts the wider type, even when it already \
                has another candidate's exact type. Give the constructors \
                different arities, or parameter types neither of which \
                accepts the other."
    );
}

/// Reason fragments of the `trait_default_not_carried` diagnostic, one per way a
/// dependency trait's default body fails to carry into the implementing crate.
pub mod carry_reason {
    /// The trait has type parameters each implementer binds.
    pub fn generic_trait() -> String {
        "the trait is generic, and each implementer binds its type parameters".to_string()
    }

    /// The trait's resolved contract has no entry for the method.
    pub fn contract_missing() -> String {
        "the trait's contract has no such method".to_string()
    }

    /// The body uses a construct whose names the implementing crate would
    /// resolve in its own namespace.
    pub fn construct(what: &str) -> String {
        format!("its body uses {what}, which this crate would read in its own namespace")
    }
}
