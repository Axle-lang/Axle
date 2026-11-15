//! The stage table `axle build --verbose` prints for codegen: one place for
//! every row name and its nesting depth.
//!
//! Four modules record into that one table: the emit entry points, the
//! per-unit workers, the object writer and the linker step.
//!
//! A row spelled differently in one of them prints a second row under a name
//! nobody compares against the first. The depths matter likewise: the renderer
//! nests by them, and a stage filed at its parent's depth reads as work done
//! beside it.

use std::time::Duration;

use axle_common::Profiler;

/// Codegen's own stages, printed one level below its phase row.
pub(crate) const STAGE_DEPTH: u8 = 1;

/// HIR → LLVM IR, including the stdlib bitcode fold.
pub(crate) const IR_BUILD: &str = "ir-build";

/// The LLVM pass pipeline.
pub(crate) const LLVM_OPT: &str = "llvm-opt";

/// Object emission plus the link, as one block.
pub(crate) const EMIT_LINK: &str = "emit+link";

/// The whole-program module a split build lowers to learn which bodies the
/// program reaches, then throws away.
///
/// Named apart from [`IR_BUILD`]: only a split build pays it, and a second
/// `ir-build` row would be read as the per-unit one beneath it.
pub(crate) const REACH_PROBE: &str = "reach-probe";

/// The stages inside [`EMIT_LINK`].
pub(crate) const EMIT_DEPTH: u8 = 2;

/// LLVM's backend turning a module into machine code. A split build files the
/// per-unit maximum here.
pub(crate) const OBJ_EMIT: &str = "obj-emit";

/// The link step, one per build whatever the unit count.
pub(crate) const LINK: &str = "link";

/// The stages inside [`OBJ_EMIT`].
pub(crate) const BACKEND_DEPTH: u8 = 3;

/// `Module::verify` at the emit choke point. Timed apart because it walks the
/// whole module, a share of `obj-emit` a reader would attribute to code
/// generation.
pub(crate) const VERIFY: &str = "verify";

/// Building a `TargetMachine`, when the emit site had none to share. A fixed
/// cost (scraping the CPU name and feature string) that reads as a slower
/// backend if fused with it.
pub(crate) const MACHINE: &str = "machine";

/// `TargetMachine::write_to_file` proper: instruction selection, register
/// allocation, assembly emission.
pub(crate) const BACKEND: &str = "backend";

/// File a stage the caller measured itself: the counterpart of
/// [`axle_common::timed`] for a maximum across concurrent workers and the two
/// halves of the kernel's emit door, which have no block here to wrap.
///
/// Both read `—` in the memory columns, since a working-set delta across
/// threads describes neither; anything with a block to wrap uses `timed`.
pub(crate) fn record(prof: Option<&Profiler>, name: &'static str, depth: u8, dur: Duration) {
    if let Some(prof) = prof {
        prof.record(name, depth, dur);
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;

    /// The renderer groups rows by name, so two stages spelled alike would print
    /// as one row and lose a column of the report. Every stage name is pairwise
    /// distinct.
    #[test]
    fn test_stage_row_names_are_pairwise_distinct() {
        let names = [
            IR_BUILD,
            LLVM_OPT,
            EMIT_LINK,
            REACH_PROBE,
            OBJ_EMIT,
            LINK,
            VERIFY,
            MACHINE,
            BACKEND,
        ];
        let distinct: HashSet<&str> = names.iter().copied().collect();
        assert_eq!(distinct.len(), names.len(), "names: {names:?}");
    }

    /// The renderer nests a row under the one at the depth before it, so the
    /// codegen stage sits beneath the phase, the emit stages beneath the emit
    /// block, and the backend stages beneath the object write. Equal depths
    /// would read them as siblings of their parent.
    #[test]
    fn test_stage_depths_nest_codegen_under_emit_under_backend() {
        let depths = [STAGE_DEPTH, EMIT_DEPTH, BACKEND_DEPTH];
        assert!(
            depths.windows(2).all(|pair| pair[0] < pair[1]),
            "depths: {depths:?}"
        );
    }
}
