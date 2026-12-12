//! The one door into this crate: [`Lowering`] takes the crates of a build and
//! returns their HIR.
//!
//! Entry: one AST per crate, dependency-first, each already vetted and
//! filtered for the target ([`LoweringOptions::vet_and_select`]). Exit: a
//! [`Lowered`] program with frozen name tables, and the diagnostics lowering
//! earned. The loop is [`per_crate`]; what a crate leaves its dependents is
//! [`exports`].
//!
//! [`declared_bindings`] is the one question answered without lowering: what
//! a source's functions declare about how they bind, read off the AST alone.

mod crate_front;
mod exports;
mod per_crate;
mod select;

use axle_common::{timed, Profiler};
use axle_hir_core::ids::CrateId;

use axle_ast::program::Program;
use axle_hir::program::HirProgram;
use axle_hir_exports::StdlibMetadata;

pub use crate_front::CrateFront;

pub use crate::hir_builder::annotation::DeclaredBinding;
pub use crate::hir_builder::ctx::LoweringOptions;
pub use crate::hir_builder::pre_passes::declared_bindings::{declared_bindings, DeclaredBindings};
pub use crate::hir_builder::pre_passes::link_libs;
pub use crate::hir_builder::stdlib_class::TemplateKind;

use crate::hir_builder::ctx::LowerCtx;
use crate::SemanticError;

/// Whether the build declares crate boundaries.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CrateBoundaries {
    /// One program: every name lives in one view.
    None,
    /// A workspace: stdlib names go to a shared view, each crate's own to a
    /// view discarded before the next, and each crate records its exports.
    Declared,
}

/// What lowering hands the passes.
pub struct Lowered {
    /// The typed program. It may carry `HirType::Error` nodes when `errors`
    /// is not empty.
    pub program: HirProgram,
    /// Every diagnostic lowering raised, in the order it raised them.
    pub errors: Vec<SemanticError>,
}

/// One lowering run over the crates of a build.
pub struct Lowering<'a> {
    ctx: LowerCtx,
    /// Crates to lower, dependency-first. One entry for a single program.
    crates: Vec<CrateFront<'a>>,
    boundaries: CrateBoundaries,
}

impl<'a> Lowering<'a> {
    /// Lower one program, with no crate boundary.
    pub fn of_program(
        ast: &'a Program,
        options: LoweringOptions,
        stdlib: Option<&StdlibMetadata>,
    ) -> Self {
        let root = CrateFront {
            id: CrateId::ROOT,
            deps: Vec::new(),
            ast,
        };
        Self::build(vec![root], CrateBoundaries::None, options, stdlib)
    }

    /// Lower the crates of a workspace into one program, sharing one id space.
    pub fn of_workspace(
        crates: Vec<CrateFront<'a>>,
        options: LoweringOptions,
        stdlib: Option<&StdlibMetadata>,
    ) -> Self {
        Self::build(crates, CrateBoundaries::Declared, options, stdlib)
    }

    /// `stdlib` is a table, not a knob: it decides which constructor of the
    /// context runs, and the options then arrive whole.
    fn build(
        crates: Vec<CrateFront<'a>>,
        boundaries: CrateBoundaries,
        options: LoweringOptions,
        stdlib: Option<&StdlibMetadata>,
    ) -> Self {
        let mut ctx = match stdlib {
            Some(meta) => LowerCtx::with_stdlib_metadata(meta.clone()),
            None => LowerCtx::new(),
        };
        ctx.opts = options;
        Self {
            ctx,
            crates,
            boundaries,
        }
    }

    fn has_crate_boundaries(&self) -> bool {
        self.boundaries == CrateBoundaries::Declared
    }

    /// Lower every crate, then freeze the name tables.
    #[must_use]
    pub fn run(mut self, profiler: Option<&Profiler>) -> Lowered {
        timed(profiler, "lower", 1, || self.lower_all_crates());
        timed(profiler, "freeze", 1, || self.freeze());
        let errors = self.ctx.take_errors();
        Lowered {
            program: self.ctx.program,
            errors,
        }
    }

    /// Freeze the name → id tables, which later phases must not mutate, and
    /// publish the node-id high-water mark so id-minting passes continue from
    /// the same counter.
    fn freeze(&mut self) {
        self.ctx.naming.ids.freeze();
        let next = self.ctx.next_hir_node_id();
        self.ctx.program.set_node_id_watermark(next);
    }
}
