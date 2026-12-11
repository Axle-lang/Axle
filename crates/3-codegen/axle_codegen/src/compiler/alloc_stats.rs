//! Which allocator entries `--alloc-stats` redirects onto their counting
//! stand-ins.
//!
//! The rewriting itself is `module::redirect_symbols`'s and names no language;
//! what is here is the table of Axle runtime symbols and the flag that installs
//! it. Run on the **linked** module, after the stdlib and runtime bitcodes are
//! folded in, so the tally covers their allocations too.

use axle_common::abi::symbol;

use axle_codegen_llvm_kernel::ir::IrResult;
use axle_codegen_llvm_kernel::module;
use axle_codegen_llvm_kernel::module::Module;

/// The symbols `--alloc-stats` swaps, paired with what they become.
///
/// Five families, and the first is not an allocator — which is why the table is
/// named for the flag:
///
/// * **The exit**, swapped for one that writes the tally. Deciding at compile
///   time is what lets the linker discard the reporter, and the formatting and
///   panic path behind it, from a build that does not count.
/// * **The libc four**, `free` included: the gap between allocations and frees
///   is itself a reading.
/// * **The huge tier and the buffer grow**, whose `libc::malloc` / `libc::free` /
///   `libc::realloc` happen inside the staticlib where no module-level redirect
///   reaches them. Without these an array-heavy program reads as never freeing.
/// * **The string-buffer recycler**, where a string buffer actually goes, and
///   the owned-string drop in front of it: that drop reaches the recycler from
///   inside the staticlib, so only redirecting it itself makes the release
///   visible. An allocation the compiler routed somewhere new is not one that
///   stopped happening.
/// * **The exception free**, the release of an object the module `malloc`ed
///   and the runtime hands back.
pub(crate) const ALLOC_STATS_REDIRECTS: [(&str, &str); 13] = [
    (symbol::EXIT, symbol::STATS_EXIT),
    (symbol::MALLOC, symbol::STATS_MALLOC),
    (symbol::CALLOC, symbol::STATS_CALLOC),
    (symbol::REALLOC, symbol::STATS_REALLOC),
    (symbol::FREE, symbol::STATS_FREE),
    (symbol::HUGE_ALLOC, symbol::STATS_HUGE_ALLOC),
    (symbol::HUGE_CALLOC, symbol::STATS_HUGE_CALLOC),
    (symbol::HUGE_FREE, symbol::STATS_HUGE_FREE),
    (symbol::BUFFER_REALLOC, symbol::STATS_BUFFER_REALLOC),
    (symbol::STRING_POOL_ALLOC, symbol::STATS_STRING_POOL_ALLOC),
    (symbol::STRING_POOL_FREE, symbol::STATS_STRING_POOL_FREE),
    (symbol::STRING_FREE, symbol::STATS_STRING_FREE),
    (symbol::EXCEPTION_FREE, symbol::STATS_EXCEPTION_FREE),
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
    use axle_common::IntBits;

    use axle_codegen_llvm_kernel::calls::FnParams;
    use axle_codegen_llvm_kernel::ir::Context;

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
            symbol::BUFFER_REALLOC,
            symbol::STRING_POOL_ALLOC,
            symbol::STRING_POOL_FREE,
            symbol::STRING_FREE,
            symbol::EXCEPTION_FREE,
        ] {
            assert!(sources.contains(&entry), "`{entry}` is not redirected");
        }
    }

    /// The owned-string drop is redirected onto its own stand-in, not onto the
    /// pool's: it takes the data pointer where the pool's takes a base and a
    /// size, so the two signatures are not interchangeable.
    #[test]
    fn test_alloc_stats_redirects_the_owned_string_drop_to_its_own_shim() {
        let target = ALLOC_STATS_REDIRECTS
            .iter()
            .find(|(from, _)| *from == symbol::STRING_FREE)
            .map(|(_, to)| *to);
        assert_eq!(target, Some(symbol::STATS_STRING_FREE));
    }

    /// The redirect reaches a module's call to the drop: a declaration of
    /// `axle_string_free` becomes the stand-in, as the module a stats build
    /// hands it holds only a declaration of it.
    #[test]
    fn test_redirect_allocators_renames_the_owned_string_drop() {
        let ctx = Context::new();
        let module = ctx.open_module("string_drop");
        let ptr = ctx.types().pointer();
        module.declare_function(
            symbol::STRING_FREE,
            FnParams::new().and(ptr).fn_type_void(ctx.types()),
            None,
        );
        assert_eq!(
            redirect_allocators(&module).expect("a well-formed table"),
            1
        );
        assert!(module.function(symbol::STATS_STRING_FREE).is_some());
        assert!(module.function(symbol::STRING_FREE).is_none());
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
        let ctx = Context::new();
        let module = ctx.open_module("alloc");
        let i64t = ctx.types().int(IntBits::B64);
        let ptr = ctx.types().pointer();
        module.declare_function(symbol::MALLOC, FnParams::new().and(i64t).fn_type(ptr), None);
        module.declare_function(
            symbol::FREE,
            FnParams::new().and(ptr).fn_type_void(ctx.types()),
            None,
        );
        assert_eq!(
            redirect_allocators(&module).expect("a well-formed table"),
            2
        );
        assert!(module.function(symbol::STATS_MALLOC).is_some());
        assert!(module.function(symbol::STATS_FREE).is_some());
        assert!(module.function(symbol::MALLOC).is_none());
    }
}
