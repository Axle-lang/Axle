//! The crossing between one `.axle` declaration and the shim that backs it.

use std::collections::BTreeSet;
use std::path::Path;

use super::classes::{short, RaisedClasses};

/// What the crossing needs to know about one matched declaration ↔ shim pair.
pub(crate) struct FallibleShim<'a> {
    /// The classes the shim's body can arm.
    pub(crate) raised: &'a RaisedClasses,
    /// Count of `*mut AxleException` parameters — the codegen-omitted
    /// placeholder a fallible shim carries.
    pub(crate) exc_ptr_count: usize,
    /// The classes the `.axle` declaration's `!` clause names.
    pub(crate) declared: &'a [String],
    /// How the diagnostic names the declaration (`method 'X.y'`, `free
    /// function 'y'`).
    pub(crate) description: &'a str,
    /// The mangled symbol the shim exports.
    pub(crate) symbol: &'a str,
    /// The `.axle` file the declaration was read from.
    pub(crate) axle_file: &'a Path,
}

/// The refusal, or `None` when the two halves agree.
///
/// One direction only: the shim's reachability is the fact, and the
/// declaration must state it. An unreachable declared class (a shim proven
/// fallible that never raises on some inputs) is harmless — it costs a poll
/// and no correctness.
pub(crate) fn crossing_issue(shim: FallibleShim<'_>) -> Option<String> {
    if !shim.raised.arms() {
        return None;
    }
    if shim.exc_ptr_count == 0 {
        return Some(format!(
            "native {} in `{}`: Rust shim `{}` can raise, but takes no \
             `*mut AxleException` parameter — a raising shim must carry the \
             codegen-omitted error placeholder",
            shim.description,
            shim.axle_file.display(),
            shim.symbol,
        ));
    }
    if shim.declared.is_empty() {
        return Some(format!(
            "native {} in `{}`: Rust shim `{}` can raise, but its declaration \
             carries no `!` clause — name the exception class(es) it raises so \
             callers get the post-call poll",
            shim.description,
            shim.axle_file.display(),
            shim.symbol,
        ));
    }
    if shim.raised.unknown {
        return Some(format!(
            "native {} in `{}`: Rust shim `{}` raises a class the build cannot \
             determine — pass the class as a constant (`raise(err, \
             exception_class_name::X, …)`), so the declaration can be checked",
            shim.description,
            shim.axle_file.display(),
            shim.symbol,
        ));
    }
    let declared: BTreeSet<String> = shim.declared.iter().map(|name| short(name)).collect();
    let missing: Vec<&str> = shim
        .raised
        .classes
        .iter()
        .filter(|class| !declared.contains(*class))
        .map(String::as_str)
        .collect();
    if missing.is_empty() {
        return None;
    }
    Some(format!(
        "native {} in `{}`: Rust shim `{}` can raise {}, but its declaration's \
         `!` clause names only {} — a catch on the declared class does not take \
         the raised one, so the call needs the class in its effect set",
        shim.description,
        shim.axle_file.display(),
        shim.symbol,
        missing.join(", "),
        shim.declared.join(", "),
    ))
}
