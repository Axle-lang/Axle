//! **E0740** — a constructor that may complete with a non-nullable heap
//! field left unassigned.
//!
//! A bare `Shared<T>` / `Weak<T>` / owned-object / array / string field
//! satisfies [`zero_init_owner::zero_init_is_a_dangling_owner`]: its zero
//! value is read back as a live pointer — the synthesised destructor
//! releases it (`RefcountDec` / `DropArray` / `StringFree`, each reading
//! through the base pointer) and every access dereferences it.
//! When a constructor leaves such a field unwritten on a path that *completes*
//! construction, `ctor_init` reports `ctor_inits_all = false` and the object
//! is zero-initialised — the field becomes a null pointer that violates its
//! non-null type, and its teardown dereferences the null header (a SEGFAULT).
//!
//! This rule proves, per constructor, that every such field is *definitely
//! assigned* on every path that reaches a normal exit. It is the field
//! counterpart of the E0010 local definite-assignment rule and shares its
//! conservatism contract: a forward dataflow carrying "fields assigned so far",
//! intersected at each branch join, with an arm that `return`s / `throw`s (or
//! terminally `break`s / `continue`s) dropped from the join.
//!
//! A `throw` completes construction abnormally: the half-built object is
//! abandoned (never torn down), so a field unassigned only on a throwing path
//! is fine — the throw arm simply leaves the join. A bare `return` in a
//! constructor is a *normal* exit, so every field must already be assigned
//! there; the rule checks each one.
//!
//! Classes with a base (`extends`) are skipped, mirroring `ctor_init`: proving
//! coverage across the base constructor needs inter-constructor analysis this
//! pass does not model, so it stays conservative and reports nothing there.
//!
//! # The degenerate case: no constructor at all
//!
//! The rule above is per *constructor*, so a class that declares none was never
//! visited — and a class with no constructor assigns no field, which is the
//! same defect with none of the analysis. `class Holder { r : Shared<Leaf>; }`
//! built an instance whose `r` was null, and its teardown dereferenced that
//! null; the load feeding the release even carried `!nonnull`, so LLVM read the
//! path as undefined and deleted the function outright.
//!
//! [`report_classes_with_no_constructor`] closes it, over the same
//! [`zero_init_is_a_dangling_owner`] field set and reading the same constructor
//! index `zero_init` reads — so "has a constructor" cannot mean one thing here
//! and another where the memset is decided.
//!
//! A `struct` is excluded: it has no constructors *by design* and is built by a
//! brace literal that names every field. So is a class synthesised from stdlib
//! metadata, whose constructor lives in the stdlib build rather than in this
//! compilation.

mod fields;
mod no_constructor;
mod walk;

use axle_hir::control_flow::arm_leaves_join;
use axle_hir::{HirFunctionKind, HirProgram};

use self::fields::{class_name, required_fields};
use self::no_constructor::report_classes_with_no_constructor;
use self::walk::CtorFieldInit;
use super::harness;
use crate::error::SemanticError;

/// Run the rule over every constructor in `program`.
///
/// The walk skips native constructors, which is what this check wants: one is
/// the FFI-facing declaration of a body that lives in another module, and its
/// empty body is not a path that completes construction — walking it would
/// report every required field as unassigned. The definition carrying the real
/// stores is a separate `HirFunction` the same walk visits.
pub fn check(program: &HirProgram, errors: &mut Vec<SemanticError>) {
    report_classes_with_no_constructor(program, errors);
    harness::for_each_user_function(program, errors, |f, errors| {
        let HirFunctionKind::Constructor { class, .. } = f.kind else {
            return;
        };
        let required = required_fields(program, class);
        if required.is_empty() {
            return;
        }
        let mut checker = CtorFieldInit::new(class, class_name(program, class), &required, errors);
        checker.visit_scope(&f.body);
        // The fall-through exit is a normal completion too — unless the whole
        // body diverges (every path returns / throws before the end), in which
        // case there is no fall-through to check.
        if !arm_leaves_join(&f.body) {
            checker.report_missing(f.body.span);
        }
    });
}
