//! Linker flag / env single-source-of-truth for the binary stage.
//!
//! Every linker *policy* flag — dead-section GC, ICF, link-time merge,
//! symbol strip, stack hardening, dynamic-symbol scoping — is declared
//! here as a `const` (never an inline literal at the call site), so a
//! flag rename or a policy change lands in one place. `linker.rs` reads
//! these and assembles the per-platform `Command`; this module holds no
//! logic beyond the pure `elf_strip_flag` selector. The *structural*
//! driver options that carry no size/hardening policy (`-fuse-ld`, `-o`,
//! `-B`, the `-l`/`-L` system libs) stay inline in `linker.rs`.
//!
//! Split by platform: the `/…` MSVC-shaped flags feed `lld-link` on
//! Windows targets; the `-Wl,…` GNU-ld-shaped flags feed the cc-driven
//! `ld.lld` on Unix (ELF) targets; the macOS `-Wl,…` set feeds ld64.
//! The three sets are never mixed on one line.

// ── Shared ───────────────────────────────────────────────────────────

/// Env sentinel honoured by `axle profile`: when set, keep the
/// symbol / debug information the profiler (`axle profile` / blondie)
/// needs to resolve sampled addresses — a sidecar `.pdb` on Windows,
/// the `.symtab` on ELF. Unset (the release default) strips it for the
/// smallest binary.
pub const ENV_AXLE_DEBUG_INFO: &str = "AXLE_DEBUG_INFO";

// ── Windows (lld-link, MSVC link.exe shape) ──────────────────────────

/// A console program, and — because no `/ENTRY` is named beside it — one
/// entered through the CRT's own `mainCRTStartup`, which initialises the C
/// runtime, calls `main`, and turns its return into the process exit code.
///
/// `/ENTRY:main` reads as the smaller answer and is the wrong one: it makes the
/// program's entry the Axle `main`, so the CRT is never initialised and never
/// torn down. Two things depend on that teardown running — `axle profile`
/// writes its dump from an `atexit` hook, and every buffered `stdout` write is
/// flushed there. What made it look like it worked is that `ucrtbase.dll`
/// initialises itself when it is loaded, so the allocator answered while the
/// startup that owns everything else had not run; against a statically linked
/// CRT there is no such DLL and the first allocation faults.
///
/// Axle's `main` takes no arguments and the startup passes three. The C calling
/// convention leaves the arguments to the caller, so the extra ones are ignored.
pub(super) const LINKER_SUBSYSTEM_CONSOLE: &str = "/SUBSYSTEM:console";
pub(super) const LINKER_LIB_KERNEL32: &str = "/DEFAULTLIB:kernel32.lib";
pub(super) const LINKER_LIB_NTDLL: &str = "/DEFAULTLIB:ntdll.lib";
pub(super) const LINKER_LIB_USER32: &str = "/DEFAULTLIB:user32.lib";
pub(super) const LINKER_LIB_WS2_32: &str = "/DEFAULTLIB:ws2_32.lib";
pub(super) const LINKER_LIB_ADVAPI32: &str = "/DEFAULTLIB:advapi32.lib";
pub(super) const LINKER_LIB_USERENV: &str = "/DEFAULTLIB:userenv.lib";
pub(super) const LINKER_LIB_UCRT: &str = "/DEFAULTLIB:ucrt.lib";
pub(super) const LINKER_LIB_MSVCRT: &str = "/DEFAULTLIB:msvcrt.lib";
pub(super) const LINKER_LIB_VCRUNTIME: &str = "/DEFAULTLIB:vcruntime.lib";

/// The static CRT, refused rather than merely not asked for.
///
/// The three above select the dynamic CRT. An object may *also* carry its own
/// `/DEFAULTLIB` directive, and the Axle archives do: they are compiled
/// `+crt-static` — [`.cargo/config.toml`](../../../../../../.cargo/config.toml)
/// forces it so the compiler's own heap matches the `/MT` LLVM libraries it
/// links — so every one of their objects asks the linker for `libcmt`,
/// `libucrt` and `libvcruntime` as well. Two CRTs in one image is two heaps: a
/// block allocated through one and freed through the other is a corruption no
/// diagnostic reports.
///
/// Refusing them by name is what makes the choice above binding, and it fails
/// the *link* rather than the run when the two disagree.
pub(super) const LINKER_NO_STATIC_CRT: [&str; 3] = [
    "/NODEFAULTLIB:libcmt.lib",
    "/NODEFAULTLIB:libucrt.lib",
    "/NODEFAULTLIB:libvcruntime.lib",
];
// `BCryptGenRandom`, pulled in by `getrandom` (the stdlib RNG / hash
// seed source in `axle_stdlib::native::numeric::random`).
pub(super) const LINKER_LIB_BCRYPT: &str = "/DEFAULTLIB:bcrypt.lib";

/// `/OPT:REF,ICF`: drop unreferenced sections (`REF`) and fold
/// byte-identical COFF sections (`ICF`) — the lld-link analogue of the
/// Unix `--gc-sections` + `--icf` pair, kept explicit so a linker
/// default flip can't silently disable size stripping.
pub(super) const LINKER_OPT_REF_ICF: &str = "/OPT:REF,ICF";
/// `/DEBUG`: emit a sidecar `.pdb` populated from the COFF
/// public-symbol table (consumed by `axle profile` / blondie).
pub(super) const LINKER_DEBUG_PDB_WINDOWS: &str = "/DEBUG";

// ── Unix (cc -fuse-ld=lld, GNU-ld / ELF shape) ───────────────────────

/// `--as-needed`: drop `DT_NEEDED` entries for shared libraries that
/// end up unreferenced. Order-sensitive — it only governs libraries
/// that follow it on the link line, so it must precede every `-l<lib>`.
pub(super) const LINKER_AS_NEEDED: &str = "-Wl,--as-needed";
/// `-z noexecstack`: mark `PT_GNU_STACK` non-executable — a hardening
/// default so an object missing the `.note.GNU-stack` marker can't
/// force an executable stack.
pub(super) const LINKER_NOEXECSTACK: &str = "-Wl,-z,noexecstack";
/// `--exclude-libs,ALL`: keep the archive-member symbols (the C
/// staticlibs) out of the dynamic symbol table of the executable.
pub(super) const LINKER_EXCLUDE_LIBS_ALL: &str = "-Wl,--exclude-libs,ALL";
/// `--strip-all`: drop the symbol table and the debug sections — the
/// release default (smallest binary, no profilable symbol names).
pub(super) const LINKER_STRIP_ALL: &str = "-Wl,--strip-all";
/// `--strip-debug`: drop the debug sections but keep `.symtab`, so
/// `axle profile` can still resolve function names when
/// `AXLE_DEBUG_INFO` asks for it.
pub(super) const LINKER_STRIP_DEBUG: &str = "-Wl,--strip-debug";
/// `--gc-sections`: drop unreferenced ELF sections — the linker-level
/// dead-code strip complementing the pass pipeline's DCE.
pub(super) const LINKER_GC_SECTIONS: &str = "-Wl,--gc-sections";
/// `-no-pie`: link a position-dependent (non-PIE) executable. Emitted
/// only for a final ELF executable built under `RelocMode::Static`,
/// matching the absolute relocations that machine produces. Trades ASLR
/// for smaller, faster relocations; the `--pie` CLI flag forces the
/// build back to `PIC` and suppresses this. Never on macOS (ld64 rejects
/// the GNU spelling) or Windows (COFF).
pub(super) const LINKER_NO_PIE: &str = "-no-pie";
/// `--build-id=none`: suppress the `.note.gnu.build-id` section, whose
/// hash of the linked image otherwise varies run-to-run. Dropping it
/// serves the same reproducible-output goal as the generic target CPU.
pub(super) const LINKER_BUILD_ID_NONE: &str = "-Wl,--build-id=none";
/// `--icf=safe`: fold binary-identical function bodies lld proves are
/// never address-compared. Axle monomorphises generics, so a generic
/// instantiated for several concrete types leaves binary-identical
/// bodies in the linked `.o`s (incl. the C staticlibs) the pass-level
/// `mergefunc` never sees together; `safe` (not `all`) preserves
/// function-pointer identity across instantiations.
pub(super) const LINKER_ICF_SAFE: &str = "-Wl,--icf=safe";
/// `-O2`: enable lld's own string / section merging at link time.
pub(super) const LINKER_LTO_O2: &str = "-Wl,-O2";

// ── macOS (ld64, Mach-O shape) ───────────────────────────────────────

/// `-dead_strip`: ld64's dead-section elimination — the Mach-O analogue
/// of `--gc-sections` (ld64 rejects the GNU-ld spelling).
pub(super) const LINKER_DEAD_STRIP_MACOS: &str = "-Wl,-dead_strip";
/// `-S`: strip debug symbols from the linked Mach-O image.
pub(super) const LINKER_STRIP_MACOS: &str = "-Wl,-S";

/// ELF strip flag selector: keep the symbol table (`--strip-debug`)
/// when symbol names are wanted for profiling, else strip everything
/// (`--strip-all`) for the smallest release binary.
pub(super) fn elf_strip_flag(keep_symbols: bool) -> &'static str {
    if keep_symbols {
        LINKER_STRIP_DEBUG
    } else {
        LINKER_STRIP_ALL
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A profile run (`AXLE_DEBUG_INFO` set) keeps `.symtab` via
    /// `--strip-debug`; the release default drops everything with
    /// `--strip-all`. Tested through the pure selector so the branch is
    /// deterministic (no process-global env mutation).
    #[test]
    fn test_elf_strip_flag_profiling_keeps_symbols() {
        assert_eq!(elf_strip_flag(true), LINKER_STRIP_DEBUG);
    }

    #[test]
    fn test_elf_strip_flag_release_strips_all() {
        assert_eq!(elf_strip_flag(false), LINKER_STRIP_ALL);
    }
}
