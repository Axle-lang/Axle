//! Linker flag / env single-source-of-truth for the binary stage.
//!
//! Every linker *policy* flag (dead-section GC, ICF, link-time merge, symbol
//! strip, stack hardening, dynamic-symbol scoping) is a `const` here, so a
//! rename or policy change lands in one place. `argv.rs` assembles the
//! per-platform command line from them; the only logic here is the pure
//! `SymbolRetention` selector. The structural driver options carrying no
//! size or hardening policy (`-fuse-ld`, `-o`, `-B`, the system `-l` libs) stay
//! inline in `argv.rs`.
//!
//! Split by platform, and never mixed on one line: `/…` MSVC-shaped flags feed
//! `lld-link`; `-Wl,…` GNU-ld-shaped flags feed the cc-driven `ld.lld` on ELF;
//! the macOS `-Wl,…` set feeds ld64.

use std::env;

// ── Shared ───────────────────────────────────────────────────────────

/// When set, the link keeps the symbols the profiler (`axle profile` /
/// blondie) resolves sampled addresses with: a sidecar `.pdb` on Windows, the
/// `.symtab` on ELF. Unset, the release default strips them.
pub const ENV_AXLE_DEBUG_INFO: &str = "AXLE_DEBUG_INFO";

// ── Windows (lld-link, MSVC link.exe shape) ──────────────────────────

/// A console program entered through the CRT's own `mainCRTStartup` (no
/// `/ENTRY` is named beside it), which initialises the C runtime, calls
/// `main`, and turns its return into the exit code.
///
/// `/ENTRY:main` would skip CRT init and teardown, and `axle profile` writes
/// its dump from an `atexit` hook and every buffered `stdout` write is flushed
/// there. A dynamic CRT hides the omission because `ucrtbase.dll` initialises
/// itself on load; a static one has no such DLL and the first allocation
/// faults.
///
/// Axle's `main` takes no arguments and the startup passes three; the C calling
/// convention leaves them to the caller, so the extras are ignored.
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

/// The static CRT, refused by name rather than merely not asked for.
///
/// The libs above select the dynamic CRT, but the Axle archives are compiled
/// `+crt-static` (matching the `/MT` LLVM libraries the compiler links), so
/// each object also asks for `libcmt`, `libucrt` and `libvcruntime`. Two CRTs
/// in one image is two heaps, and a block freed through the other corrupts
/// silently. Refusing them fails the *link* rather than the run.
pub(super) const LINKER_NO_STATIC_CRT: [&str; 3] = [
    "/NODEFAULTLIB:libcmt.lib",
    "/NODEFAULTLIB:libucrt.lib",
    "/NODEFAULTLIB:libvcruntime.lib",
];
/// `BCryptGenRandom`, pulled in by `getrandom` (the stdlib RNG and hash seed
/// source).
pub(super) const LINKER_LIB_BCRYPT: &str = "/DEFAULTLIB:bcrypt.lib";

/// `/OPT:REF,ICF`: drop unreferenced sections and fold byte-identical COFF
/// sections, the lld-link analogue of `--gc-sections` + `--icf`; explicit so a
/// linker default cannot silently disable size stripping.
pub(super) const LINKER_OPT_REF_ICF: &str = "/OPT:REF,ICF";
/// `/DEBUG`: emit a sidecar `.pdb` populated from the COFF
/// public-symbol table (consumed by `axle profile` / blondie).
pub(super) const LINKER_DEBUG_PDB_WINDOWS: &str = "/DEBUG";

// ── Unix (cc -fuse-ld=lld, GNU-ld / ELF shape) ───────────────────────

/// `--as-needed`: drop `DT_NEEDED` entries for unreferenced shared libraries.
/// It governs only libraries that follow it, so it precedes every `-l<lib>`.
pub(super) const LINKER_AS_NEEDED: &str = "-Wl,--as-needed";
/// `-z noexecstack`: mark `PT_GNU_STACK` non-executable, so an object missing
/// the `.note.GNU-stack` marker cannot force an executable stack.
pub(super) const LINKER_NOEXECSTACK: &str = "-Wl,-z,noexecstack";
/// `--exclude-libs,ALL`: keep the archive-member symbols (the C
/// staticlibs) out of the dynamic symbol table of the executable.
pub(super) const LINKER_EXCLUDE_LIBS_ALL: &str = "-Wl,--exclude-libs,ALL";
/// `--strip-all`: drop the symbol table and debug sections, the release
/// default.
pub(super) const LINKER_STRIP_ALL: &str = "-Wl,--strip-all";
/// `--strip-debug`: drop the debug sections but keep `.symtab`, so
/// `axle profile` resolves function names when `AXLE_DEBUG_INFO` asks.
pub(super) const LINKER_STRIP_DEBUG: &str = "-Wl,--strip-debug";
/// `--gc-sections`: drop unreferenced ELF sections — the linker-level
/// dead-code strip complementing the pass pipeline's DCE.
pub(super) const LINKER_GC_SECTIONS: &str = "-Wl,--gc-sections";
/// `-no-pie`: link a position-dependent executable, matching the absolute
/// relocations of `Reloc::Static`. Emitted only for a final ELF executable;
/// `--pie` forces `PIC` and suppresses it. Never on macOS (ld64 rejects the
/// GNU spelling) or Windows (COFF).
pub(super) const LINKER_NO_PIE: &str = "-no-pie";
/// `--build-id=none`: drop the `.note.gnu.build-id` section, whose hash of the
/// linked image otherwise varies run to run; reproducible output, like the
/// generic target CPU.
pub(super) const LINKER_BUILD_ID_NONE: &str = "-Wl,--build-id=none";
/// `--icf=safe`: fold binary-identical function bodies lld proves are never
/// address-compared. Monomorphised generics leave identical bodies across the
/// linked objects that the pass-level `mergefunc` never sees together; `safe`
/// (not `all`) preserves function-pointer identity across instantiations.
pub(super) const LINKER_ICF_SAFE: &str = "-Wl,--icf=safe";
/// `-O2`: enable lld's own string / section merging at link time.
pub(super) const LINKER_LTO_O2: &str = "-Wl,-O2";

// ── macOS (ld64, Mach-O shape) ───────────────────────────────────────

/// `-dead_strip`: ld64's `--gc-sections` (ld64 rejects the GNU-ld spelling).
pub(super) const LINKER_DEAD_STRIP_MACOS: &str = "-Wl,-dead_strip";
/// `-S`: strip debug symbols from the linked Mach-O image.
pub(super) const LINKER_STRIP_MACOS: &str = "-Wl,-S";

/// Whether the linked image keeps the symbol names a profiler resolves
/// addresses with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum SymbolRetention {
    /// The release default: smallest binary, no profilable names.
    Strip,
    /// A profile run: `.symtab` on ELF, a sidecar `.pdb` on Windows.
    Keep,
}

impl SymbolRetention {
    /// What [`ENV_AXLE_DEBUG_INFO`] asks for.
    pub(super) fn from_environment() -> Self {
        if env::var_os(ENV_AXLE_DEBUG_INFO).is_some() {
            Self::Keep
        } else {
            Self::Strip
        }
    }

    /// The ELF strip flag: `--strip-debug` keeps `.symtab`, `--strip-all`
    /// drops everything.
    pub(super) fn elf_strip_flag(self) -> &'static str {
        match self {
            Self::Keep => LINKER_STRIP_DEBUG,
            Self::Strip => LINKER_STRIP_ALL,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A profile run keeps `.symtab` via `--strip-debug`; the release default
    /// drops everything with `--strip-all`. Tested through the pure selector
    /// so the branch needs no process-global env mutation.
    #[test]
    fn test_elf_strip_flag_profiling_keeps_symbols() {
        assert_eq!(SymbolRetention::Keep.elf_strip_flag(), LINKER_STRIP_DEBUG);
    }

    #[test]
    fn test_elf_strip_flag_release_strips_all() {
        assert_eq!(SymbolRetention::Strip.elf_strip_flag(), LINKER_STRIP_ALL);
    }
}
