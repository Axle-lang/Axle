//! Object-orientation diagnostics — the `abstract` contract family
//! (`E0022`..`E0025`). Abstract classes and methods are a
//! compile-time obligation: Axle resolves method calls statically, so
//! an abstract base method can never be selected at runtime. These
//! factories turn each way of breaking that contract into a span'd,
//! hinted diagnostic routed through the standard `SemanticError::*`
//! surface (CONV-008).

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
}
