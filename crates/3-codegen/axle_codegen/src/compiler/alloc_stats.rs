//! Which allocator entries `--alloc-stats` redirects onto their counting
//! stand-ins.
//!
//! The mechanism — rewriting every reference to one symbol into a reference to
//! another, and refusing a definition rather than silently leaving it alone —
//! is `module::redirect_symbols`'s, and names no language. What is here is the
//! *table*: ten pairs of Axle runtime symbols, and the decision that this flag
//! is what installs them.
//!
//! Run on the **linked** module, after the stdlib and runtime bitcodes are
//! folded in, so the tally covers their allocations too.

use inkwell::module::Module;

use axle_codegen_kernel::ir::IrResult;
use axle_codegen_kernel::module;
use axle_common::abi::symbol;

/// The symbols `--alloc-stats` swaps, paired with what they become.
///
/// Four families, for four different reasons — and the first is not an
/// allocator at all, which is why the table is named for the *flag* rather than
/// for allocation:
///
/// * **The exit.** `__axle_exit` is swapped for one that writes the tally
///   before leaving. A guard taken at runtime would leave the reporter — and
///   the formatting and panic path behind it — linked into every binary; only
///   deciding at compile time lets the linker discard it.
/// * **The libc four.** `free` is redirected alongside the three allocating
///   entries because the gap between allocations and frees is itself a reading:
///   a build that allocates far more than it frees is holding memory, whatever
///   its peak looks like.
/// * **The huge tier.** `__axle_runtime_huge_alloc` and its pair are runtime
///   functions, so the `libc::malloc` / `libc::free` they perform happens
///   inside the staticlib where no module-level redirect reaches it. Without
///   them an array-heavy program reads as allocating and never freeing.
/// * **The string-buffer recycler.** Not a libc entry at all, but the one a
///   string buffer actually goes through, and the one a text-heavy program
///   reaches most. An allocation the compiler routed somewhere new is not one
///   that stopped happening, and leaving it out is what makes the tally say so.
pub(crate) const ALLOC_STATS_REDIRECTS: [(&str, &str); 10] = [
    (symbol::EXIT, symbol::STATS_EXIT),
    (symbol::MALLOC, symbol::STATS_MALLOC),
    (symbol::CALLOC, symbol::STATS_CALLOC),
    (symbol::REALLOC, symbol::STATS_REALLOC),
    (symbol::FREE, symbol::STATS_FREE),
    (symbol::HUGE_ALLOC, symbol::STATS_HUGE_ALLOC),
    (symbol::HUGE_CALLOC, symbol::STATS_HUGE_CALLOC),
    (symbol::HUGE_FREE, symbol::STATS_HUGE_FREE),
    (symbol::STRING_POOL_ALLOC, symbol::STATS_STRING_POOL_ALLOC),
    (symbol::STRING_POOL_FREE, symbol::STATS_STRING_POOL_FREE),
];

/// Redirect every allocator entry `module` references onto its counting
/// stand-in, and report how many were redirected.
///
/// An allocator the module never references is simply absent, so a count below
/// the table's length is normal: no single program calls every entry.
///
/// # Errors
/// See `module::redirect_symbols`: an entry refused for a reason about the
/// module is an error, an entry the module never references is not.
pub(crate) fn redirect_allocators(module: &Module<'_>) -> IrResult<usize> {
    module::redirect_symbols(module, &ALLOC_STATS_REDIRECTS)
}

#[cfg(test)]
mod tests {
    use inkwell::context::Context;

    use super::*;

    /// Every allocator entry a module can reference is in the table. A build
    /// that covers all but one reports less than it did — a number wrong in the
    /// direction of looking good, which is the failure this test exists to make
    /// impossible. Two entries are here because their absence was caught that
    /// way: the huge tier frees through the runtime, so an array-heavy program
    /// read as never freeing; and the string recycler is where a string buffer
    /// actually goes, so a text-heavy one reported a fraction of what it
    /// performs.
    #[test]
    fn test_alloc_stats_redirects_cover_every_allocator_entry() {
        let sources: Vec<&str> = ALLOC_STATS_REDIRECTS
            .iter()
            .map(|(from, _)| *from)
            .collect();
        for entry in [
            symbol::MALLOC,
            symbol::CALLOC,
            symbol::REALLOC,
            symbol::FREE,
            symbol::HUGE_ALLOC,
            symbol::HUGE_CALLOC,
            symbol::HUGE_FREE,
            symbol::STRING_POOL_ALLOC,
            symbol::STRING_POOL_FREE,
        ] {
            assert!(sources.contains(&entry), "`{entry}` is not redirected");
        }
    }

    /// Each source is redirected once and each target used once. A repeated
    /// entry would leave the second redirect finding its target occupied and
    /// silently doing nothing.
    #[test]
    fn test_allocator_redirects_have_no_duplicate() {
        for (i, (from, to)) in ALLOC_STATS_REDIRECTS.iter().enumerate() {
            for (other_from, other_to) in ALLOC_STATS_REDIRECTS.iter().skip(i + 1) {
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
        module.add_function(symbol::MALLOC, ptr.fn_type(&[i64t.into()], false), None);
        module.add_function(
            symbol::FREE,
            ctx.void_type().fn_type(&[ptr.into()], false),
            None,
        );
        assert_eq!(
            redirect_allocators(&module).expect("a well-formed table"),
            2
        );
        assert!(module.get_function(symbol::STATS_MALLOC).is_some());
        assert!(module.get_function(symbol::STATS_FREE).is_some());
        assert!(module.get_function(symbol::MALLOC).is_none());
    }
}
