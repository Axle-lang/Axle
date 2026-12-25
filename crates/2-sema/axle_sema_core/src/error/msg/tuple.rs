//! Tuple diagnostics — destructuring a value into several names.
//!
//! Element access (`t.0`) reports through [`access`](super::access): it is a
//! member access like any other and shares that page's vocabulary. What is
//! here is the binding form, where the failures are about the *shape* of the
//! value rather than one element of it.

use axle_diagnostics::Span;

use crate::error::diag::def_error;
use crate::error::{ErrorCode, SemanticError};

use super::access::counted;

impl SemanticError {
    def_error!(
        destructure_of_non_tuple(found: &str) = E0754,
        "`let (…) = …` needs a tuple, but this value is a `{found}`",
        label = "not a tuple",
        hint = "Read the fields one by one (`let x = v.field;`), or return a tuple from \
                the function: `fn f() : (i32, i32)`."
    );

    def_error!(
        for_of_destructure_needs_protocol(found: &str) = E0754,
        "`for ((a, b) of …)` needs a value that gives tuples, and `{found}` gives one \
         element at a time",
        hint = "Use one name, and take the tuple apart in the body: `let (a, b) = pair;`. \
                A class with `hasNext()` and `next() : (A, B)` can be walked this way \
                directly."
    );

    def_error!(
        tuple_label_not_found(name: &str, available: &str) = E0016,
        "This tuple has no element named `{name}`; its names are {available}",
        hint = "The names are the ones written in the type of the tuple. Use one of them, \
                or read the element by its number: `t.0`, `t.1`."
    );

    def_error!(
        tuple_has_no_labels(name: &str, arity: usize) = E0016,
        "The elements of this tuple have no names, so `.{name}` does not exist",
        hint = "Read them by number, from `t.0` (there are {arity}), or name them in the \
                type: `fn size() : (w: i32, h: i32)` allows `s.w`."
    );

    /// E0755: `let (a, b) = t` with another number of names than the tuple has.
    pub fn destructure_arity_mismatch(names: usize, arity: usize, span: Span) -> Self {
        let names = counted(names, "name");
        Self::new(
            ErrorCode::E0755,
            format!("This line gives {names}, but the tuple has {}", counted(arity, "element")),
            span,
        )
        .with_primary_label(format!("{names} here"))
        .with_hint(format!("Write {arity} names, and start the ones you do not use with `_`, so that no value is lost by mistake."))
    }
}
