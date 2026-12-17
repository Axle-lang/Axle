//! Class-field element counts — turn a field-rooted receiver's
//! [`HirLenSource::Header`] into the constant the field's allocator gives it.
//!
//! ## The gap it fills
//!
//! A receiver rooted at a **field** (`self.rows[i]`) has no declaring binding —
//! [`super::len_source`] completes only a receiver rooted at a **local** — so it
//! reaches codegen as `Header` and every guard pays a header GEP plus a load.
//! This pass supplies the number for the one shape where it is a property of the
//! *class*: a field whose every assignment in the whole program allocates the
//! same compile-time count has that count in every instance, so no reasoning
//! about which object a receiver denotes is needed.
//!
//! ## The premise — when it is sound
//!
//! The claim holds only if **every** assignment to the field, anywhere in the
//! program, allocates the same count: one assignment with a different (or
//! dynamic) count invalidates the whole field, and [`scan`] refuses it. A count
//! that arrives as a **constructor parameter** adds a second enumeration: the
//! value lives at the construction sites, so [`constructors`] requires every
//! site of the class's own constructor to pass the same compile-time constant,
//! and the class to declare exactly one constructor (a site names no
//! constructor, so two leave the sites unattributable). One site that passes a
//! runtime value, or two that disagree, disqualifies the field. The direction
//! is conservative — a field with any unaccounted write or site stays `Header`,
//! keeping the load and its guard; only a fully-accounted field earns
//! `Const(n)`.
//!
//! Entry: `len_source` has run, so a field-rooted access already carries
//! `Header`. Exit: such an access carries `Const(n)` when its field qualifies,
//! and is untouched otherwise. Submodules: [`candidates`], [`constructors`],
//! [`count`], [`local_count`], [`scan`], [`stamp`].

mod candidates;
mod constructors;
mod count;
mod local_count;
mod scan;
mod stamp;

use axle_hir_core::ids::TypeId;

use axle_hir::program::HirProgram;
use axle_hir::visitor::HirVisitMut;

/// A class field, keyed the way both a read (`HirFieldExpr`) and a write
/// (`HirLValue::Field`) spell it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(in crate::hir_analyses) struct FieldKey {
    origin: TypeId,
    index: u32,
}

/// Entry point — rewrite `Header` to `Const(n)` on every access rooted at a
/// field whose element count is a whole-program constant.
///
/// The stamp walks every non-native function, and a non-`async` lambda is one:
/// lowering hoists it to a top-level function before the analyses run. An
/// `async` lambda is refused (E0700) and never reaches here, so no compiling
/// body is left unstamped. A hoisted lambda body's writes are read by the scan
/// like any other function's, so it can disqualify a field exactly as a method
/// does.
pub(crate) fn run(program: &mut HirProgram) {
    let lens = scan::qualified_fields(program);
    if lens.is_empty() {
        return;
    }
    for f in program.iter_user_functions_mut() {
        stamp::Stamp::new(&lens).visit_block(&mut f.body);
    }
}

#[cfg(test)]
mod tests;
