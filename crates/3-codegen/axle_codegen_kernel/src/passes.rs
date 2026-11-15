//! Running LLVM's New Pass Manager over a module.
//!
//! The back end decides *which* pipeline a compile deserves — that reads an
//! optimisation level, which is an Axle-side choice. What happens after is
//! plumbing: build the option set, hand LLVM the spec and the machine, and turn
//! its refusal into a typed error. None of it names an Axle type, which is what
//! puts it here.
//!
//! [`PassBuilderOptions`] is a mutable bag a caller fills in before the run, so
//! two sites wanting the same pipeline can disagree about it silently — one
//! sets a flag, the other forgets, and the difference is an optimisation that
//! did not happen. [`PassPipeline`] makes the option part of the request.

use std::borrow::Cow;

use inkwell::passes::PassBuilderOptions;

use crate::builder::{IrError, IrResult};
use crate::ir_module::Module;
use crate::target::Machine;

/// Whether the run folds functions with identical bodies.
///
/// Worth its own type rather than a `bool` because the two answers are not
/// symmetric: merging is a size win the back end asks for on monomorphised
/// generic bodies, and refusing it is what every other pipeline wants.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MergeFunctions {
    Yes,
    No,
}

/// One pass-manager run: the pipeline spec, and every option that is not
/// carried by the spec string.
#[derive(Debug, Clone, Copy)]
pub struct PassPipeline<'a> {
    /// The spec LLVM parses — `default<O2>`, `globaldce`, a comma-separated
    /// list. Its grammar is LLVM's, and a spec it cannot parse comes back as
    /// [`IrError`] rather than a panic.
    pub spec: &'a str,
    /// Passes appended after `spec` in the same run, in the same grammar.
    /// `None` leaves the spec as the whole request.
    pub tail: Option<&'a str>,
    pub merge_functions: MergeFunctions,
}

impl<'a> PassPipeline<'a> {
    /// The spec alone, with every option left at LLVM's default.
    pub fn plain(spec: &'a str) -> Self {
        Self {
            spec,
            tail: None,
            merge_functions: MergeFunctions::No,
        }
    }

    /// The text LLVM parses: the spec, then the tail after a comma.
    fn full_spec(&self) -> Cow<'a, str> {
        match self.tail {
            Some(tail) => Cow::Owned(format!("{},{tail}", self.spec)),
            None => Cow::Borrowed(self.spec),
        }
    }
}

/// Run `pipeline` over `module`, aimed at `machine`.
///
/// # Errors
/// [`IrError::Shape`] carrying LLVM's own text when it refuses the spec or a
/// pass fails. The caller renders it; nothing here decides what a user reads.
pub fn run_pipeline(
    module: &Module<'_>,
    machine: &Machine,
    pipeline: PassPipeline<'_>,
) -> IrResult<()> {
    let module = module.llvm();
    let opts = PassBuilderOptions::create();
    match pipeline.merge_functions {
        MergeFunctions::Yes => opts.set_merge_functions(true),
        MergeFunctions::No => {}
    }
    module
        .run_passes(&pipeline.full_spec(), machine.llvm(), opts)
        .map_err(|e| IrError::shape_detail(PIPELINE_FAILED, e.to_string()))
}

/// LLVM refused the pipeline: an unparseable spec, or a pass that failed.
const PIPELINE_FAILED: &str = "run_pipeline: the pass manager refused the pipeline";

#[cfg(test)]
mod tests {
    use super::*;

    /// Without a tail the request is the spec alone, and it is borrowed rather than
    /// copied: the common case allocates nothing.
    #[test]
    fn test_full_spec_without_a_tail_is_the_spec_borrowed() {
        let pipeline = PassPipeline::plain("default<O2>");

        assert_eq!(&*pipeline.full_spec(), "default<O2>");
        assert!(matches!(pipeline.full_spec(), Cow::Borrowed(_)));
    }

    /// The tail joins the spec with a comma, because LLVM reads one comma-separated
    /// pipeline; a tail dropped here would be a pass that never runs.
    #[test]
    fn test_full_spec_with_a_tail_joins_it_after_a_comma() {
        let pipeline = PassPipeline {
            tail: Some("globaldce"),
            ..PassPipeline::plain("function(simplifycfg)")
        };

        assert_eq!(&*pipeline.full_spec(), "function(simplifycfg),globaldce");
    }
}
