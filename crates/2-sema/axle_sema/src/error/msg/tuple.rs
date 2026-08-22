//! Tuple diagnostics — reading an element by the name its type gave it.
//!
//! Access by *index* (`t.0`) reports through [`access`](super::access): it is
//! a member access like any other and shares that page's vocabulary. What is
//! here is what names add, where the failure is about the shape of the type
//! rather than one element of it.

use crate::error::diag::def_error;
use crate::error::SemanticError;

impl SemanticError {
    def_error!(
        tuple_label_not_found(name: &str, available: &str) = E0016,
        "this tuple has no element named `{name}` — the names it was \
         declared with are {available}",
        hint = "A name is a reading aid over a position, so it has to be one \
                the tuple's *type* was written with. Every element is also \
                readable by its index (`t.0`, `t.1`)."
    );

    def_error!(
        tuple_has_no_labels(name: &str, arity: usize) = E0016,
        "this tuple's elements were not named, so `.{name}` has nothing to \
         resolve to — it has {arity} element(s), read by position",
        hint = "Write the names on the type to read them back — \
                `fn size() : (w: i32, h: i32)` is what makes `s.w` legal. \
                Otherwise read the element by its index."
    );

}
