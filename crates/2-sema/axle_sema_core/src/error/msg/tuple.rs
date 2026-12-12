//! Tuple diagnostics — destructuring a value into several names.
//!
//! Element access (`t.0`) reports through [`access`](super::access): it is a
//! member access like any other and shares that page's vocabulary. What is
//! here is the binding form, where the failures are about the *shape* of the
//! value rather than one element of it.

use crate::error::diag::def_error;
use crate::error::SemanticError;

impl SemanticError {
    def_error!(
        destructure_of_non_tuple(found: &str) = E0754,
        "cannot take apart a value of type `{found}` — `let (…) = …` reads \
         elements by position, and only a tuple has them",
        hint = "A class or struct answers by name, so read its fields \
                individually (`let x = v.field;`). To bind several results \
                from one call, return a tuple: `fn f() : (i32, i32)`."
    );

    def_error!(
        for_of_destructure_needs_protocol(found: &str) = E0754,
        "a name list in `for … of` needs an iterator that returns tuples, and \
         `{found}` is walked element by element",
        hint = "A range or an array binds one value per pass. Use a single name \
                and take the tuple apart in the body (`let (a, b) = pair;`), or \
                iterate a class that declares `hasNext()` / `next() : (A, B)`."
    );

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

    def_error!(
        destructure_arity_mismatch(names: usize, arity: usize) = E0755,
        "this binding names {names} value(s), but the tuple has {arity}",
        hint = "Every element is bound, or none is — a shorter list would \
                silently drop a value that was returned on purpose. Name the \
                ones you do not need too, with a `_`-prefixed name."
    );
}
