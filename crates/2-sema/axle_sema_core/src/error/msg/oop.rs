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

use axle_diagnostics::Span;

use crate::error::diag::def_error;
use crate::error::{ErrorCode, SemanticError};

/// The declaration that gives a type a trait.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TraitGrant {
    /// `class C : Trait`: a declared type lists its traits after its name.
    Header { keyword: &'static str },
    /// `impl Trait for i32`: a primitive has no header to list them in.
    ImplBlock,
}

use super::access::{counted, counted_arguments};

impl SemanticError {
    def_error!(
        base_layout_unavailable(class: &str, base: &str) = E0742,
        "The fields of base class `{base}` are not available here, so `{class}` \
         cannot be laid out",
        label = "extends `{base}` here",
        hint = "Check that `{base}` is declared or imported, and that no class above \
                `{class}` extends itself."
    );

    def_error!(
        class_in_trait_list(name: &str, base: &str) = E0033,
        "`{base}` is a class, and the `:` list of `{name}` names the traits it declares",
        label = "a class, not a trait",
        hint = "A base class is written with `extends`, before the traits: \
                `class {name} extends {base} : TraitA, TraitB`."
    );

    /// A type argument or a receiver that does not satisfy the trait `bound`.
    /// The hint shows the declaration that grants it, which `grant` decides.
    pub fn trait_bound_not_satisfied(ty: &str, bound: &str, grant: TraitGrant, span: Span) -> Self {
        let declaration = match grant {
            TraitGrant::Header { keyword } => format!("{keyword} {ty} : {bound} {{ … }}"),
            TraitGrant::ImplBlock => format!("impl {bound} for {ty} {{ … }}"),
        };
        Self::new(
            ErrorCode::E0601,
            format!("`{ty}` does not have the trait `{bound}`, which is required here"),
            span,
        )
        .with_primary_label(format!("`{ty}` is not declared with `{bound}`"))
        .with_hint(format!(
            "Write `{declaration}`: having the methods is not enough, the type must declare \
             the trait. Or remove the bound from the type parameter."
        ))
    }

    def_error!(
        generic_owned_element_unsupported(ty: &str) = E0604,
        "This collection cannot hold a `{ty}`: nothing would release what its elements own",
        hint = "Hold shared objects: `Shared<{ty}>` as the element type, and `share new \
                {ty}(…)` to add one. Only a class can be shared, so a struct that holds an \
                array or an object must become one."
    );

    def_error!(
        trait_no_declaring_class(name: &str) = E0605,
        "Trait `{name}` is declared by no class and cannot be used as a value type",
        label = "no class declares this trait",
        hint = "Declare the trait on a class (`class C : {name} {{ … }}`), or give it to \
                another type with `impl {name} for T {{ … }}`."
    );

    def_error!(
        match_type_unsupported(msg: &str) = E0602,
        "This `match type` arm is marked unsupported: {msg}",
        hint = "Use a type that another arm of the `match type` handles, or write an arm \
                for this one."
    );

    def_error!(
        cannot_infer_type_args(name: &str) = E0603,
        "The type arguments of `{name}` cannot be inferred from this call",
        hint = "Write them: `{name}<i32>(…)`, with the type you need in place of `i32`."
    );

    def_error!(
        type_args_on_non_generic(name: &str) = E0608,
        "`{name}` is not generic, so it takes no type arguments",
        hint = "Remove the `<…>`: `{name}(…)`."
    );

    def_error!(
        static_access_via_dot(receiver: &str, method: &str) = E0027,
        "Static member `{method}` on `{receiver}` must be reached with `::`, \
         not `.`",
        label = "static member reached with `.`",
        hint = "Write `{receiver}::{method}(...)`. The `.` is for the members of an object."
    );

    def_error!(
        class_missing_trait_method(class: &str, trait_name: &str, method: &str) = E0026,
        "`{class}` declares the trait `{trait_name}` but has no method `{method}`",
        label = "`{method}` is missing from this class",
        hint = "Write `pub fn {method}(…)` in `{class}`, with the signature it has in \
                `{trait_name}`."
    );

    def_error!(
        trait_default_not_carried(
            declarer: &str,
            trait_name: &str,
            method: &str,
            reason: &str,
        ) = E0026,
        "`{declarer}` has no method `{method}`, and the default body of `{trait_name}` \
         cannot be used here: {reason}",
        hint = "Write `{method}` in `{declarer}`, or simplify the default body in \
                `{trait_name}`: it may use literals, `self`, its own parameters, and the \
                fields and methods reached through them."
    );

    def_error!(
        trait_default_unavailable(declarer: &str, trait_name: &str, method: &str) = E0026,
        "`{declarer}` declares the trait `{trait_name}` but has no method `{method}`",
        hint = "Write `{method}` in `{declarer}`, with the signature it has in \
                `{trait_name}`: a call through a value typed `{trait_name}` would have \
                nothing to run."
    );

    def_error!(
        trait_method_signature_mismatch(class: &str, trait_name: &str, method: &str) = E0029,
        "`{method}` of `{class}` does not have the signature that `{trait_name}` gives it",
        label = "signature differs from the trait",
        hint = "Copy the parameter types and the return type of `{method}` from the trait \
                `{trait_name}`."
    );

    def_error!(
        impl_throws_beyond_contract(class: &str, trait_name: &str, method: &str) = E0029,
        "`{method}` of `{class}` can raise an exception that the trait `{trait_name}` \
         does not declare",
        hint = "Catch it inside `{method}`, or add it after the `!` of `{method}` in \
                `{trait_name}`: a caller that knows only the trait must see every \
                exception it can receive."
    );

    def_error!(
        throwable_declares_trait(class: &str, trait_name: &str) = E0609,
        "The exception `{class}` cannot declare the trait `{trait_name}`: an exception \
         has no traits",
        hint = "Put the methods of the trait in a class that is not an exception, and \
                keep `{class}` for what is thrown."
    );

    def_error!(
        handle_class_declares_trait(class: &str, trait_name: &str) = E0610,
        "A `{class}` cannot be used through the trait `{trait_name}`: it is a library \
         class that names a system resource",
        hint = "Type the value `{class}`, or write a class that holds it in a field, \
                declares `{trait_name}` and calls it."
    );

    /// E0001: a trait listed with another number of type arguments than it declares.
    pub fn trait_arity_mismatch(
        trait_name: &str,
        expected: usize,
        found: usize,
        span: Span,
    ) -> Self {
        let expected = counted(expected, "type argument");
        Self::new(
            ErrorCode::E0001,
            format!("Trait `{trait_name}` takes {expected}, but got {found}"),
            span,
        )
        .with_hint(format!(
            "Write {expected}, as in `class C : Iterator<i32>` for `trait Iterator<T>`."
        ))
    }

    def_error!(
        method_not_in_trait_contract(trait_name: &str, method: &str) = E0030,
        "Trait `{trait_name}` declares no method `{method}`",
        label = "not part of the trait contract",
        hint = "Declare `{method}` in `{trait_name}`, or type the value with the class \
                that has it: a value typed `{trait_name}` offers only the methods of the \
                trait."
    );

    def_error!(
        shared_handle_class_rejected(name: &str) = E0031,
        "`{name}` cannot be shared with `share new`: it is a library class that names a \
         system resource",
        hint = "Write `new {name}(...)`, or put it in a field of your own class and share \
                that class."
    );

    def_error!(
        shared_wrap_handle_class(name: &str) = E0031,
        "`{name}` cannot be shared with `share`: it is a library class that names a \
         system resource",
        hint = "Put it in a field of your own class, and share that class."
    );

    def_error!(
        shared_transition_non_class(op: &str, found: &str) = E0039,
        "`{op}` takes an object, but this value is `{found}`",
        hint = "Use it on an instance of a class: `share new Foo(...)` gives a \
                `Shared<Foo>`, and `unshare s` gives the object back. A number or a \
                `string` is copied by assignment."
    );

    def_error!(
        ownership_verb_wrong_tier(verb: &str, found: &str, takes: &str) = E0039,
        "`{verb}` takes {takes}, but the operand is `{found}`",
        hint = "Use the word for the change you want: `share` makes a `Shared<T>` from an \
                object and `unshare` gives the object back; `downgrade` makes a `Weak<T>` \
                from a `Shared<T>` and `upgrade` a `Shared<T>` from a `Weak<T>`."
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
        "`{collection}` cannot hold `{ty}`: a stored `null` would look like a missing element",
        hint = "Reading the collection gives `T | null`, where `null` means that nothing \
                is there. Store the value without `| null` and keep a separate `bool`, or \
                declare its type as a `class`."
    );

    def_error!(
        library_body_needs_a_word(callee: &str, verb: &str, ty: &str) = E0804,
        "`{callee}` {verb}, which it cannot do with a `{ty}`",
        hint = "A collection compares, hashes and orders numbers, `string`s, enums and \
                objects. Store an object, or use one of the fields as the key."
    );

    def_error!(
        plain_new_into_shared(name: &str) = E0034,
        "`new {name}(...)` gives an object with one owner, but a `Shared<{name}>` is expected",
        hint = "Write `share new {name}(...)`, or share an object you already have with \
                `share x`. A shared object keeps a count of its owners, which `new` alone \
                does not create."
    );

    def_error!(
        inheritance_cycle(name: &str) = E0032,
        "Class `{name}` extends itself through its base classes",
        label = "this class comes back to itself",
        hint = "Remove one `extends` from the cycle: every class must reach one that \
                extends nothing."
    );

    def_error!(
        inheritance_too_deep(name: &str, limit: usize) = E0032,
        "Class `{name}` has more than {limit} classes above it",
        hint = "Extend a class higher up, or hold the other object in a field instead of \
                extending its class. The compiler follows no more than {limit} levels."
    );

    def_error!(
        brace_init_on_class(name: &str) = E0741,
        "`{name}` is a class, and `{name} {{ … }}` builds only a struct",
        label = "a class, not a struct",
        hint = "Write `new {name}(…)`, which runs the constructor. `{{ … }}` is for a \
                `struct`, which has none."
    );

    def_error!(
        new_on_enum(name: &str) = E0741,
        "`{name}` is an enum, and `new` does not build one",
        label = "an enum",
        hint = "Write one of its variants, as in `{name}::Variant`."
    );

    def_error!(
        new_on_trait(name: &str) = E0741,
        "`{name}` is a trait, and `new` does not build one",
        label = "a trait",
        hint = "Build a class that declares it: `class C : {name}`, then `new C(…)`."
    );

    def_error!(
        struct_literal_missing_fields(name: &str, missing: &str) = E0743,
        "`{name} {{ … }}` gives no value to {missing}",
        hint = "Write every field, give the field a default in the declaration of \
                `{name}` (`f : T = …;`), or declare it `T | null` if it can be absent. A \
                field left out would be 0 or `null`."
    );

    def_error!(
        struct_field_default_not_constant(name: &str, field: &str) = E0760,
        "The default of `{name}.{field}` must be a constant",
        hint = "Write a literal, an operation on literals, an enum variant such as \
                `Mode::On`, or a struct built from those. Give a computed value where the \
                struct is built: `{name} {{ {field}: … }}`. In a class, a default may \
                compute, because it runs in the constructor."
    );

    def_error!(
        struct_literal_duplicate_field(name: &str, field: &str) = E0744,
        "`{name} {{ … }}` gives `{field}` two values",
        label = "second value for `{field}`",
        hint = "Keep the value you meant, and remove the other."
    );

    def_error!(
        struct_spread_type_mismatch(expected: &str, found: &str) = E0747,
        "`..base` in a `{expected} {{ … }}` must be a `{expected}`, but it is `{found}`",
        hint = "Spread a `{expected}`, or write the fields one by one: two different \
                structs have no fields in common, even with the same names."
    );

    def_error!(
        static_call_on_generic_template(class: &str, method: &str, params: &str) = E0759,
        "`{class}<{params}>` takes type arguments, and `{class}::{method}(…)` gives none",
        hint = "Call the method on an object whose type is complete, such as `new \
                {class}<i32>(…).{method}(…)`, or make `{method}` a function outside the \
                class if it does not use `{params}`."
    );

    /// E0758: a static function and a method that no call tells apart.
    pub fn static_shadowed_by_instance_method(
        class: &str,
        method: &str,
        arity: usize,
        span: Span,
    ) -> Self {
        Self::new(
            ErrorCode::E0758,
            format!("`{class}` has a `static fn {method}` and a method `{method}` that both take {}, so the static one can never be called", counted_arguments(arity)),
            span,
        )
        .with_hint(format!("Rename one of the two, or give them different numbers of parameters. `{class}::{method}(…)` also calls the method of the object, on a new `{class}`."))
    }

    def_error!(
        trait_extends_non_trait(name: &str) = E0001,
        "A trait extends only other traits, and `{name}` is not one",
        hint = "Write the name of a trait in place of `{name}`, or declare a class \
                instead of a trait."
    );

    def_error!(
        ambiguous_constructor(class: &str, candidates: &str) = E0774,
        "Several constructors of `{class}` accept these arguments: {candidates}",
        label = "more than one constructor fits",
        hint = "An argument also fits a wider type: an `i32` fits an `i64` parameter. \
                Give the constructors different numbers of parameters, or types that do \
                not fit each other."
    );
}

/// Reason fragments of the `trait_default_not_carried` diagnostic, one per way a
/// dependency trait's default body fails to carry into the implementing crate.
pub mod carry_reason {
    /// The trait has type parameters each declarer binds.
    pub fn generic_trait() -> String {
        "the trait has type parameters".to_string()
    }

    /// The trait's resolved contract has no entry for the method.
    pub fn contract_missing() -> String {
        "the trait declares no such method".to_string()
    }

    /// The body uses a construct whose names the implementing crate would
    /// resolve in its own namespace.
    pub fn construct(what: &str) -> String {
        format!("its body uses {what}, which has another meaning in this crate")
    }
}
