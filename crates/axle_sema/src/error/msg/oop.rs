//! Object-orientation diagnostics — the `abstract` contract family
//! (`E0022`..`E0025`), the static-access form (`E0027`), the
//! interface-conformance family (`E0026`, `E0029`, `E0030`), the
//! handle-class `new shared` rejection (`E0031`), and the inheritance
//! graph guards (`E0032` cycle, plus the `E0001`
//! `interface_extends_non_interface` parent-shape check). Abstract
//! classes, abstract methods,
//! and interface contracts are compile-time obligations: Axle
//! resolves method calls statically, so an abstract base method can
//! never be selected at runtime and an interface receiver may only
//! call methods the contract declares. These factories turn each way
//! of breaking those contracts into a span'd, hinted diagnostic
//! routed through the standard `SemanticError::*` surface (CONV-008).

use crate::error::diag::def_error;
use crate::error::SemanticError;

impl SemanticError {
    def_error!(
        abstract_class_instantiated(name: &str) = E0022,
        "cannot create an instance of abstract class `{name}`",
        hint = "Abstract classes only define a contract. Instantiate a \
                concrete subclass that implements its abstract methods."
    );

    def_error!(
        abstract_method_in_concrete_class(method: &str, class: &str) = E0023,
        "abstract method `{method}` is declared in non-abstract class `{class}`",
        hint = "Mark `{class}` as `abstract`, or give `{method}` a body."
    );

    def_error!(
        abstract_method_not_implemented(class: &str, method: &str, base: &str) = E0024,
        "class `{class}` is not abstract but leaves the abstract method \
         `{method}` (inherited from `{base}`) unimplemented",
        hint = "Provide a concrete `fn {method}(...)` in `{class}`, or declare \
                `{class}` itself `abstract`."
    );

    def_error!(
        abstract_method_called(method: &str, class: &str) = E0025,
        "this call to `{method}` resolves to an abstract method on `{class}` — \
         Axle has no virtual dispatch, so the concrete override cannot be \
         selected through the abstract base type",
        hint = "Call `{method}` on a value of the concrete subclass type (e.g. a \
                concrete-typed field), not through the abstract base type."
    );

    def_error!(
        static_access_via_dot(receiver: &str, method: &str) = E0027,
        "static member `{method}` on `{receiver}` must be reached with `::`, \
         not `.`",
        hint = "Write `{receiver}::{method}(...)`. The `.` operator is for \
                instance members; class / utility statics use the `::` path."
    );

    def_error!(
        class_missing_interface_method(class: &str, interface: &str, method: &str) = E0026,
        "class `{class}` declares `implements {interface}` but does not provide \
         the method `{method}` that the interface requires",
        hint = "Add a concrete `fn {method}(...)` to `{class}` matching the \
                signature declared in interface `{interface}`."
    );

    def_error!(
        interface_method_signature_mismatch(class: &str, interface: &str, method: &str) = E0029,
        "method `{method}` on class `{class}` does not match the signature \
         declared by interface `{interface}`",
        hint = "Make the parameter types and return type of `{method}` on \
                `{class}` match the contract in interface `{interface}`."
    );

    def_error!(
        method_not_in_interface_contract(interface: &str, method: &str) = E0030,
        "interface `{interface}` declares no method `{method}` — a value typed \
         as `{interface}` can only call methods in the interface contract",
        hint = "Add `{method}` to interface `{interface}`, or call it on a \
                value of the concrete class type instead."
    );

    def_error!(
        shared_handle_class_rejected(name: &str) = E0031,
        "`new shared {name}(...)` is not supported — `{name}` is a stdlib handle \
         class (an `i64` registry handle), which cannot live inside a refcounted \
         `Shared<...>` header",
        hint = "Drop `shared` (`new {name}(...)`), or wrap a user-defined class \
                in `Shared<...>` instead."
    );

    def_error!(
        inheritance_cycle(name: &str) = E0032,
        "class `{name}` is part of an inheritance cycle — following its `extends` \
         chain reaches `{name}` again",
        hint = "A class may not extend itself, directly or transitively. Break the \
                cycle so every `extends` chain ends at a root class."
    );

    def_error!(
        interface_extends_non_interface(name: &str) = E0001,
        "interface parent `{name}` is not an interface — an `interface` may only \
         extend other interfaces",
        hint = "Replace `{name}` with an interface, or model the relationship with \
                a class (`class … implements {name}`) instead."
    );
}
