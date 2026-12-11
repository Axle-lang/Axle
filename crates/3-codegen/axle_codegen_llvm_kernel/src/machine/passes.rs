//! Running LLVM's New Pass Manager over a module.
//!
//! The back end decides *which* pipeline a compile deserves — that reads an
//! optimisation level, which is the caller's choice. What happens after is
//! plumbing: build the option set, hand LLVM the spec and the machine, and turn
//! its refusal into a typed error. None of it names a source-language type, which is what
//! puts it here.
//!
//! [`PassBuilderOptions`] is a mutable bag a caller fills in before the run, so
//! two sites wanting the same pipeline can disagree about it silently — one
//! sets a flag, the other forgets, and the difference is an optimisation that
//! did not happen. [`PassPipeline`] makes the option part of the request.

use std::borrow::Cow;

use inkwell::passes::PassBuilderOptions;

use super::target::Machine;
use crate::builder::{IrError, IrResult};
use crate::module::ir_module::Module;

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

/// The function passes that fold what a transformation leaves behind: an
/// `instcombine` that does not verify its fixpoint (see
/// [`run_pipeline`](super::run_pipeline) for why the check stays off),
/// then `simplifycfg`.
///
/// A macro rather than a `const` so a caller splices it into its own spec with
/// `concat!`, and every pipeline that cleans up after itself spells the
/// unverified instcombine through this one literal.
#[macro_export]
macro_rules! cleanup_function_passes {
    () => {
        "instcombine<no-verify-fixpoint>,simplifycfg"
    };
}

/// The pass name whose textual form verifies its own fixpoint.
const INSTCOMBINE: &str = "instcombine";

/// The parameter that turns that verification off.
const NO_VERIFY_FIXPOINT: &str = "no-verify-fixpoint";

/// Whether `spec` names an `instcombine` that would verify its fixpoint.
///
/// Written as text, `instcombine` checks that one iteration reached a fixpoint
/// and calls `report_fatal_error` when it did not: the whole compiler stops on
/// valid input, with no diagnostic. Missing the fixpoint in one iteration is a
/// bound of LLVM's, not a fault of the program; the `default<O…>` pipelines
/// build their own instcombine without the check.
fn names_verifying_instcombine(spec: &str) -> bool {
    spec.match_indices(INSTCOMBINE).any(|(at, _)| {
        // A pass name starts the spec or follows a separator: `aggressive-instcombine`
        // is another pass, which verifies nothing.
        let starts_a_name = spec[..at]
            .chars()
            .next_back()
            .is_none_or(|before| matches!(before, '(' | ','));
        if !starts_a_name {
            return false;
        }
        let rest = &spec[at + INSTCOMBINE.len()..];
        let params = rest
            .strip_prefix('<')
            .and_then(|inner| inner.split_once('>'))
            .map(|(params, _)| params);
        match params {
            Some(params) => !params.split(';').any(|p| p == NO_VERIFY_FIXPOINT),
            None => true,
        }
    })
}

/// Run `pipeline` over `module`, aimed at `machine`.
///
/// A spec naming an `instcombine` without `no-verify-fixpoint` is refused before
/// LLVM sees it: that pass aborts the process instead of returning an error.
///
/// # Errors
/// [`IrError::Shape`] carrying LLVM's own text when it refuses the spec or a
/// pass fails. The caller renders it; nothing here decides what a user reads.
pub fn run_pipeline(
    module: &Module<'_>,
    machine: &Machine,
    pipeline: PassPipeline<'_>,
) -> IrResult<()> {
    let spec = pipeline.full_spec();
    if names_verifying_instcombine(&spec) {
        return Err(IrError::shape_detail(
            VERIFYING_INSTCOMBINE,
            spec.into_owned(),
        ));
    }
    let module = module.llvm();
    let opts = PassBuilderOptions::create();
    match pipeline.merge_functions {
        MergeFunctions::Yes => opts.set_merge_functions(true),
        MergeFunctions::No => {}
    }
    module
        .run_passes(&spec, machine.llvm(), opts)
        .map_err(|e| IrError::shape_detail(PIPELINE_FAILED, e.to_string()))
}

/// LLVM refused the pipeline: an unparseable spec, or a pass that failed.
const PIPELINE_FAILED: &str = "run_pipeline: the pass manager refused the pipeline";

/// The spec carries an `instcombine` that would abort the process on a missed
/// fixpoint.
const VERIFYING_INSTCOMBINE: &str =
    "run_pipeline: an `instcombine` must be written `instcombine<no-verify-fixpoint>`";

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

    /// A bare `instcombine` verifies its fixpoint and aborts the process when one
    /// iteration does not reach it, so the door refuses it.
    #[test]
    fn test_names_verifying_instcombine_bare_pass_is_refused() {
        assert!(names_verifying_instcombine(
            "function(loop-vectorize,instcombine,simplifycfg)"
        ));
        assert!(names_verifying_instcombine("instcombine"));
    }

    /// Parameters other than `no-verify-fixpoint` leave the check on.
    #[test]
    fn test_names_verifying_instcombine_other_params_are_refused() {
        assert!(names_verifying_instcombine(
            "function(instcombine<max-iterations=2>)"
        ));
    }

    /// The parameter alone, or beside another, turns the check off; a spec with no
    /// instcombine at all is not the door's business.
    #[test]
    fn test_names_verifying_instcombine_unverified_pass_is_accepted() {
        assert!(!names_verifying_instcombine(
            "function(loop-vectorize,instcombine<no-verify-fixpoint>,simplifycfg)"
        ));
        assert!(!names_verifying_instcombine(
            "instcombine<max-iterations=2;no-verify-fixpoint>"
        ));
        assert!(!names_verifying_instcombine("default<O3>"));
    }

    /// The shared cleanup carries an instcombine, and one the door accepts.
    #[test]
    fn test_cleanup_function_passes_carry_an_unverified_instcombine() {
        let cleanup = cleanup_function_passes!();
        assert!(cleanup.contains(INSTCOMBINE));
        assert!(!names_verifying_instcombine(cleanup));
    }

    /// A pass whose name only ends in `instcombine` is another pass: the door
    /// leaves it alone.
    #[test]
    fn test_names_verifying_instcombine_a_longer_pass_name_is_not_refused() {
        assert!(!names_verifying_instcombine(
            "function(aggressive-instcombine,simplifycfg)"
        ));
        assert!(!names_verifying_instcombine("aggressive-instcombine"));
    }
}
