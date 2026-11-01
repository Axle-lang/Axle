//! Fallibility of a `#[axle_native]` shim, derived from its body and crossed
//! with the `.axle` declaration it backs.
//!
//! A native is classified by its `.axle` `!` clause alone (`may_throw`), so a
//! shim that can arm the exception slot while the declaration proves it clean
//! is a body codegen never polls. The slot is a thread-local with no frame
//! owner: it survives the return and the next unrelated poll fires it,
//! attributing the raise to a site that never made it.
//!
//! The scan asks one question of a shim's body — can it reach a raise helper —
//! and answers it over the same file, because a helper that raises sits beside
//! the shim that calls it (`read_step` → `refusal::raise`). A raise reached
//! through a sibling module is not followed; that would need the crate's whole
//! call graph, and those shims declare their `!` by construction anyway.

use std::collections::{HashMap, HashSet};
use std::path::Path;

use syn::visit::Visit;

/// The runtime's raise surface, looked up by call name. A shim that names one
/// of these can arm the exception slot, whatever its declaration says.
const RAISING_HELPERS: &[&str] = &[
    "raise",
    "io_exception",
    "parse_exception",
    "no_such_element",
    "index_out_of_bounds",
    "file_not_found",
];

/// Every call name a function body names, by last path segment
/// (`AxleException::raise` and a bare `raise` both answer `raise`).
#[derive(Default)]
struct Callees {
    names: HashSet<String>,
}

impl<'ast> Visit<'ast> for Callees {
    fn visit_expr_call(&mut self, call: &'ast syn::ExprCall) {
        if let syn::Expr::Path(path) = &*call.func {
            if let Some(segment) = path.path.segments.last() {
                self.names.insert(segment.ident.to_string());
            }
        }
        syn::visit::visit_expr_call(self, call);
    }
}

/// The functions of one parsed file whose body can arm the exception slot,
/// directly or through a same-file helper. A fixpoint because helpers nest.
pub(crate) fn raising_functions(file: &syn::File) -> HashSet<String> {
    let mut callees: HashMap<String, HashSet<String>> = HashMap::new();
    for item in &file.items {
        let syn::Item::Fn(func) = item else {
            continue;
        };
        let mut visitor = Callees::default();
        visitor.visit_block(&func.block);
        callees.insert(func.sig.ident.to_string(), visitor.names);
    }

    let mut raising: HashSet<String> = callees
        .iter()
        .filter(|(_, names)| {
            names
                .iter()
                .any(|name| RAISING_HELPERS.contains(&name.as_str()))
        })
        .map(|(function, _)| function.to_string())
        .collect();
    loop {
        let mut changed = false;
        for (function, names) in &callees {
            if raising.contains(function) {
                continue;
            }
            if names.iter().any(|name| raising.contains(name)) {
                raising.insert(function.to_string());
                changed = true;
            }
        }
        if !changed {
            return raising;
        }
    }
}

/// What the crossing needs to know about one matched declaration ↔ shim pair.
pub(crate) struct FallibleShim<'a> {
    /// Whether the shim's body can reach the runtime's raise door.
    pub(crate) raises: bool,
    /// Count of `*mut AxleException` parameters — the codegen-omitted
    /// placeholder a fallible shim carries.
    pub(crate) exc_ptr_count: usize,
    /// Whether the `.axle` declaration's `!` clause is empty.
    pub(crate) throws_empty: bool,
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
/// declaration must state it. An unreachable `!` (a shim proven fallible that
/// never raises on some inputs) is harmless — it costs a poll and no
/// correctness.
pub(crate) fn crossing_issue(shim: FallibleShim<'_>) -> Option<String> {
    if !shim.raises {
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
    if shim.throws_empty {
        return Some(format!(
            "native {} in `{}`: Rust shim `{}` can raise, but its declaration \
             carries no `!` clause — name the exception class(es) it raises so \
             callers get the post-call poll",
            shim.description,
            shim.axle_file.display(),
            shim.symbol,
        ));
    }
    None
}
