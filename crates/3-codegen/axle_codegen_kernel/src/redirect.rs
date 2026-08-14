//! Symbol redirection — point every call to one function at another.
//!
//! A back-end that wants to observe or wrap a callee it does not own has two
//! options: walk every basic block rewriting call instructions, or rename the
//! callee's declaration. This module does the second, because the first can
//! miss a call site and the second cannot: a `call` references the callee
//! *value*, not its name, so renaming the declaration redirects every existing
//! reference — direct calls, invokes, and a function pointer taken into a
//! global alike — in one operation that has no per-site failure mode.
//!
//! # Only a declaration is redirectable
//!
//! Renaming a *definition* moves its body to the new name and leaves every
//! caller pointing at a symbol this module no longer defines: a link error at
//! best, and at worst a silent bind to a same-named symbol from another object.
//! [`redirect_symbol`] refuses that case rather than performing it.
//!
//! # What the redirect preserves
//!
//! The declaration object is unchanged apart from its name, so its parameter
//! attributes and its function attributes travel with it — including the
//! `allockind` / `alloc-family` / `allocsize` set by which LLVM recognises an
//! allocator. Attribute-driven reasoning therefore still fires on the redirected
//! symbol. Reasoning keyed on the literal name `malloc` does not, so a module
//! whose allocations are redirected can retain an allocation a name-matching
//! peephole would have removed. That is a bounded, one-directional bias: the
//! redirected build never allocates *less* than the plain one.
//!
//! Pure inkwell mechanism — references no domain type (R-09). The names it
//! pairs come from `axle_common::abi`, the shared constant table both the
//! back-end and the runtime already read; *whether* to run a redirect is the
//! back-end's decision and the only part of this that lives outside here.

use axle_common::abi;
use inkwell::module::Module;

/// Why a redirect did not happen.
///
/// A missing source symbol is [`RedirectOutcome::Absent`] rather than an error:
/// asking a module that never allocates to redirect `malloc` is a well-formed
/// request with nothing to do, and a caller redirecting a set of symbols should
/// not have to know in advance which ones this module happens to reference.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RedirectOutcome {
    /// The declaration was renamed; every reference now resolves to `to`.
    Redirected,
    /// No function named `from` exists in this module.
    Absent,
    /// `from` carries a body here. Renaming it would move the definition and
    /// orphan its callers, so nothing was changed.
    IsDefinition,
    /// A function named `to` already exists. Redirecting onto it would need the
    /// two signatures to agree, which this module does not verify, so nothing
    /// was changed.
    TargetExists,
}

/// Every allocator entry a compiled module can call, paired with its counting
/// stand-in.
///
/// Written down once, here, rather than at the call site: a table that covers
/// six of the seven leaves a build reporting less than it did, which reads as a
/// result rather than as a gap. The names come from
/// [`axle_common::abi::symbol`], so a pair cannot drift from the symbol the
/// back-end emits or from the one the runtime defines.
///
/// Two families, for two different reasons:
///
/// * **The libc four.** `free` is redirected alongside the three allocating
///   entries because the gap between allocations and frees is itself a reading
///   — a build that allocates far more than it frees is holding memory,
///   whatever its peak looks like.
/// * **The huge tier.** `__axle_runtime_huge_alloc` and its pair are runtime
///   functions, so the `libc::malloc` / `libc::free` they perform happens
///   inside the staticlib where no module-level redirect reaches it. Omitting
///   them made every array-heavy program read as allocating and never freeing.
pub const ALLOCATOR_REDIRECTS: [(&str, &str); 7] = [
    (abi::symbol::MALLOC, abi::symbol::STATS_MALLOC),
    (abi::symbol::CALLOC, abi::symbol::STATS_CALLOC),
    (abi::symbol::REALLOC, abi::symbol::STATS_REALLOC),
    (abi::symbol::FREE, abi::symbol::STATS_FREE),
    (abi::symbol::HUGE_ALLOC, abi::symbol::STATS_HUGE_ALLOC),
    (abi::symbol::HUGE_CALLOC, abi::symbol::STATS_HUGE_CALLOC),
    (abi::symbol::HUGE_FREE, abi::symbol::STATS_HUGE_FREE),
];

/// Redirect every allocator entry this module references onto its counting
/// stand-in, and report how many were redirected.
///
/// Intended to run on the *linked* module — after the stdlib and runtime
/// bitcodes are folded in — so the tally covers their allocations too. An
/// allocator the module never references is simply absent (see
/// [`RedirectOutcome::Absent`]), so a count below four is normal.
pub fn redirect_allocators(module: &Module<'_>) -> usize {
    redirect_symbols(module, &ALLOCATOR_REDIRECTS)
}

/// Apply a table of redirects, returning how many were performed.
///
/// Every pair is attempted; a pair that finds nothing to do does not stop the
/// others, because the table describes a family of symbols and a given module
/// references an arbitrary subset of it.
pub fn redirect_symbols(module: &Module<'_>, pairs: &[(&str, &str)]) -> usize {
    pairs
        .iter()
        .filter(|(from, to)| redirect_symbol(module, from, to) == RedirectOutcome::Redirected)
        .count()
}

/// Point every reference to `from` at the name `to`.
///
/// Returns what happened; see [`RedirectOutcome`]. The operation is idempotent
/// in the useful sense: a second call with the same pair finds `from` absent.
pub fn redirect_symbol(module: &Module<'_>, from: &str, to: &str) -> RedirectOutcome {
    let Some(decl) = module.get_function(from) else {
        return RedirectOutcome::Absent;
    };
    if decl.count_basic_blocks() > 0 {
        return RedirectOutcome::IsDefinition;
    }
    if module.get_function(to).is_some() {
        return RedirectOutcome::TargetExists;
    }
    decl.as_global_value().set_name(to);
    RedirectOutcome::Redirected
}

#[cfg(test)]
mod tests {
    use super::*;
    use inkwell::context::Context;
    use inkwell::module::Module;

    /// A module declaring `alloc` and calling it once from `caller`.
    fn module_calling_a_declaration<'ctx>(ctx: &'ctx Context) -> Module<'ctx> {
        let module = ctx.create_module("redirect");
        let i64t = ctx.i64_type();
        let ptr = ctx.ptr_type(inkwell::AddressSpace::default());
        let decl = module.add_function("alloc", ptr.fn_type(&[i64t.into()], false), None);
        let caller = module.add_function("caller", ctx.void_type().fn_type(&[], false), None);
        let entry = ctx.append_basic_block(caller, "entry");
        let builder = ctx.create_builder();
        builder.position_at_end(entry);
        builder
            .build_call(decl, &[i64t.const_int(8, false).into()], "p")
            .expect("call builds");
        builder.build_return(None).expect("ret builds");
        module
    }

    /// The point of the whole module: the call site follows the rename without
    /// being visited. If this ever needs a per-instruction walk to hold, the
    /// mechanism has been replaced by a weaker one.
    #[test]
    fn test_redirect_symbol_moves_the_existing_call_site() {
        let ctx = Context::create();
        let module = module_calling_a_declaration(&ctx);
        assert_eq!(
            redirect_symbol(&module, "alloc", "counted_alloc"),
            RedirectOutcome::Redirected
        );
        let ir = module.print_to_string().to_string();
        assert!(ir.contains("call ptr @counted_alloc("), "{ir}");
        assert!(!ir.contains("@alloc("), "the old name must be gone: {ir}");
        assert!(module.verify().is_ok(), "{ir}");
    }

    /// A symbol this module never references is nothing to do, not a failure —
    /// a caller redirects a set and cannot know which members are present.
    #[test]
    fn test_redirect_symbol_absent_source_is_not_an_error() {
        let ctx = Context::create();
        let module = ctx.create_module("empty");
        assert_eq!(
            redirect_symbol(&module, "alloc", "counted_alloc"),
            RedirectOutcome::Absent
        );
    }

    /// The guard that matters: renaming a definition would move the body and
    /// leave every caller bound to a symbol this module no longer defines.
    #[test]
    fn test_redirect_symbol_refuses_a_definition() {
        let ctx = Context::create();
        let module = ctx.create_module("defined");
        let f = module.add_function("alloc", ctx.void_type().fn_type(&[], false), None);
        let entry = ctx.append_basic_block(f, "entry");
        let builder = ctx.create_builder();
        builder.position_at_end(entry);
        builder.build_return(None).expect("ret builds");
        assert_eq!(
            redirect_symbol(&module, "alloc", "counted_alloc"),
            RedirectOutcome::IsDefinition
        );
        assert!(module.get_function("alloc").is_some(), "left in place");
    }

    /// Every allocator entry a module can reference is in the table. A build
    /// that redirects six of the seven reports less than it did — a number
    /// wrong in the direction of looking good, which is the failure this test
    /// exists to make impossible. The huge tier is listed for a reason its own
    /// absence hid: it freed through the runtime, so leaving it out made an
    /// array-heavy program read as never freeing.
    #[test]
    fn test_allocator_redirects_cover_every_allocator_entry() {
        let sources: Vec<&str> = ALLOCATOR_REDIRECTS.iter().map(|(from, _)| *from).collect();
        for entry in [
            abi::symbol::MALLOC,
            abi::symbol::CALLOC,
            abi::symbol::REALLOC,
            abi::symbol::FREE,
            abi::symbol::HUGE_ALLOC,
            abi::symbol::HUGE_CALLOC,
            abi::symbol::HUGE_FREE,
        ] {
            assert!(sources.contains(&entry), "`{entry}` is not redirected");
        }
    }

    /// Each source is redirected once and each target used once. A repeated
    /// entry would leave the second redirect finding its target occupied and
    /// silently doing nothing.
    #[test]
    fn test_allocator_redirects_have_no_duplicate() {
        for (i, (from, to)) in ALLOCATOR_REDIRECTS.iter().enumerate() {
            for (other_from, other_to) in ALLOCATOR_REDIRECTS.iter().skip(i + 1) {
                assert_ne!(from, other_from, "`{from}` is redirected twice");
                assert_ne!(to, other_to, "`{to}` is a target twice");
            }
        }
    }

    /// The batch applies to a module referencing only part of the family, which
    /// is every real module: absent entries are skipped, present ones move.
    #[test]
    fn test_redirect_allocators_moves_only_what_the_module_references() {
        let ctx = Context::create();
        let module = ctx.create_module("alloc");
        let i64t = ctx.i64_type();
        let ptr = ctx.ptr_type(inkwell::AddressSpace::default());
        module.add_function(
            abi::symbol::MALLOC,
            ptr.fn_type(&[i64t.into()], false),
            None,
        );
        module.add_function(
            abi::symbol::FREE,
            ctx.void_type().fn_type(&[ptr.into()], false),
            None,
        );
        assert_eq!(redirect_allocators(&module), 2);
        assert!(module.get_function(abi::symbol::STATS_MALLOC).is_some());
        assert!(module.get_function(abi::symbol::STATS_FREE).is_some());
        assert!(module.get_function(abi::symbol::MALLOC).is_none());
    }

    /// Redirecting onto a name that already exists would need the two
    /// signatures to agree; unverified here, so it is refused.
    #[test]
    fn test_redirect_symbol_refuses_an_occupied_target() {
        let ctx = Context::create();
        let module = module_calling_a_declaration(&ctx);
        module.add_function("counted_alloc", ctx.void_type().fn_type(&[], false), None);
        assert_eq!(
            redirect_symbol(&module, "alloc", "counted_alloc"),
            RedirectOutcome::TargetExists
        );
    }
}
