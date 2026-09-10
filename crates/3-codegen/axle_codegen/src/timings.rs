//! The stage table `axle build --verbose` prints for codegen: one place for
//! every row name and its nesting depth.
//!
//! Four modules record into that one table — the emit entry points, the
//! per-unit workers, the object writer and the linker step. A row spelled
//! differently in one of them does not fail: it prints a second row under a
//! name nobody compares against the first, which is the reading the table
//! exists to give. The depths matter for the same reason, since the renderer
//! nests by them and a stage filed at its parent's depth reads as work done
//! beside its parent rather than inside it.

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
/// Named apart from [`IR_BUILD`] deliberately: it is a cost only a split build
/// pays, and a second row spelled `ir-build` would be read as the per-unit one
/// beneath it — two numbers for the same name, with nothing to say which is
/// which.
pub(crate) const REACH_PROBE: &str = "reach-probe";

/// The stages inside [`EMIT_LINK`].
pub(crate) const EMIT_DEPTH: u8 = 2;

/// LLVM's backend turning a module into machine code. A split build files the
/// per-unit maximum here.
pub(crate) const OBJ_EMIT: &str = "obj-emit";

/// The linker subprocess — one per build, whatever the unit count.
pub(crate) const LINK: &str = "link";

/// The stages inside [`OBJ_EMIT`].
pub(crate) const BACKEND_DEPTH: u8 = 3;

/// `Module::verify` at the emit choke point. Timed apart because it walks the
/// whole module, so on a real program it is a share of `obj-emit` a reader
/// would otherwise attribute to code generation.
pub(crate) const VERIFY: &str = "verify";

/// Building a `TargetMachine`, when the emit site had none to share. Fixed
/// cost — scraping the CPU name and feature string — that reads as the backend
/// getting slower if the two are fused.
pub(crate) const MACHINE: &str = "machine";

/// `TargetMachine::write_to_file` proper: instruction selection, register
/// allocation, assembly emission.
pub(crate) const BACKEND: &str = "backend";

/// File a stage the caller measured itself.
///
/// The `record` counterpart of [`axle_common::timed`], for the two stages that
/// have no block here to wrap: a maximum taken across concurrent workers, which
/// no single interval spans, and the two halves of the kernel's emit door,
/// which reports what it spent rather than letting a caller run one without the
/// other. Both read `—` in the memory columns — a working-set delta across
/// several threads describes none of them, and the door's own halves are
/// measured on the far side of the crate boundary. Anything with a block to
/// wrap uses `timed`, and keeps its memory reading.
pub(crate) fn record(prof: Option<&Profiler>, name: &'static str, depth: u8, dur: Duration) {
    if let Some(prof) = prof {
        prof.record(name, depth, dur);
    }
}
