//! What pass 1 **refuses**, as it walks the declarations it is reserving ids for.
//!
//! Two refusals, and they are here together because both are decided from the
//! declaration alone — before any body exists, and before any other type is
//! lowered. Neither can wait for pass 3 and neither needs it.
//!
//! * A `fn` declared under a name the compiler intercepts ahead of every user
//!   function. A call would never reach it, so it is refused where it is
//!   written rather than silently shadowed at each call site.
//! * A `use` whose `std`-rooted path holds nothing. The module named, or any
//!   module below it — the pair is what makes a short path a feature and a
//!   wrong one an error.
//!
//! Entry: the AST declaration being reserved. Exit: a diagnostic on
//! `ctx.errors`, or nothing; no program state is written here.

use axle_common::abi::mod_path;
use axle_diagnostics::Span;

use crate::error::SemanticError;
use crate::hir_builder::ctx::LowerCtx;
use crate::hir_builder::expr::dispatch::calls::{
    checked_narrow, unchecked_index, vector_builtins, word_access,
};

/// Does the module path the author wrote actually hold `name`?
///
/// Only a `std`-rooted path is answered. A dependency alias is checked where it
/// is understood, by `xcrate::register_xcrate_use` (`crate_item_not_found`).
///
/// **Nothing checks a `crate::`-rooted or bare path here**, and no project
/// resolver does it either. What such a path binds is caught later and
/// elsewhere: a single-crate build concatenates its modules, so the leaf name
/// either resolves to a real declaration or resolves nowhere — and a call to a
/// name that resolves nowhere is E0002 at the call site
/// (`calls::path::free_function`). An *unused* import of a name that exists nowhere
/// is still silent; that is a gap, not a mechanism.
///
/// The rule is [`axle_hir::stdlib_metadata::StdlibMetadata::resolve_import`]:
/// the module named exactly, or any module below it. *Below* is what makes a
/// short path a feature — `use std::libc::malloc;` reaches `std/libc/mem` —
/// and the pair together is what makes a wrong path an error.
///
/// The module it resolves to is *also* what decides which declaration a `use`
/// means when two modules declare the same name — `std/io`'s
/// `trait InputStream` against `std/net`'s class of that name. That selection
/// is made where the declaration is materialised
/// (`synthesis::synthesize_imports`), from the same written path, so this
/// function answers only the yes/no it is asked.
pub(super) fn stdlib_path_holds(
    ctx: &mut LowerCtx,
    written_module: &str,
    name: &str,
    span: Span,
) -> bool {
    if written_module.split('/').next() != Some(mod_path::STD_ROOT) {
        return true;
    }
    // No library loaded at all — a bootstrap or a harness built without the
    // metadata blob. Refusing every import here would not be strictness, it
    // would be answering a question nothing was asked: there is no library to
    // be absent from.
    if ctx.stdlib_meta.modules.is_empty() {
        return true;
    }
    if ctx
        .stdlib_meta
        .resolve_import(written_module, name)
        .is_some()
    {
        return true;
    }
    // A class member named as if it were a free function is a different
    // mistake, and the call site already words it better than a path error
    // could: it names the class and shows the `Class::member(...)` form. Let
    // the binding through so that diagnostic is the one the author reads.
    if ctx.stdlib_meta.resolves_as_member(written_module, name) {
        return true;
    }
    let written = written_module.replace('/', "::");
    let err = match ctx.stdlib_meta.symbol_home(name) {
        Some(home) => {
            let home = home.replace('/', "::");
            SemanticError::import_not_under_path(name, &written, &home, span)
        }
        None => SemanticError::import_names_nothing(name, &written, span),
    };
    ctx.errors.push(err);
    false
}

/// Refuse a user `fn` declared under a name a call never resolves to it:
/// a prelude name, an intrinsic's (`getUnchecked` / `setUnchecked`), or a
/// SIMD literal constructor's (`f32x8`, …). Each of those is intercepted by
/// name ahead of every user function, so a declaration under it is
/// unreachable — refused where it is written, top-level or nested, rather
/// than silently shadowed at each call. The stdlib itself is allowed: the
/// prelude lives inside it.
pub(crate) fn reject_reserved_fn_name(ctx: &mut LowerCtx, name: &str, span: Span) {
    if ctx.opts.is_stdlib_module {
        return;
    }
    // One declaration, one diagnostic. A name in both sets is refused for the
    // same reason twice, and the prelude message is the one that names
    // something the author can look up, so it goes first.
    if ctx.prelude_has(name) {
        ctx.err(SemanticError::prelude_name_reserved(name, span));
    } else if unchecked_index::is_reserved_intrinsic_name(name)
        || checked_narrow::is_reserved_intrinsic_name(name)
        || vector_builtins::is_reserved_construct_name(name)
        || word_access::is_word_intrinsic_name(name)
    {
        ctx.err(SemanticError::reserved_intrinsic_name(name, span));
    }
}
