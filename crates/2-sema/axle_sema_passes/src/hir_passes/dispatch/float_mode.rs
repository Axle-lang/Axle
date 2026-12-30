//! What a call site must answer before a body is opened in it.
//!
//! Two questions for the passes that copy a body into a call site
//! (`inline_trivial`, `ctor_inline`, `factory_inline`): may the arguments be
//! evaluated as often as the body reads them, and does the body compute the same
//! floats here. Each is asked once the pass's own gate has accepted the callee, so
//! the refusal filed is the thing left in the way.

use axle_hir_core::ids::HirNodeId;
use axle_hir_core::verdict::FpMode;

use axle_hir::expr::HirExpr;
use axle_hir::query::CarriedFloatMode;

use axle_sema_decisions::{record, Blocker, Decision, Outcome, Subject};

/// A site a pass is about to open.
pub(super) struct OpenedSite {
    /// The pass, as the journal names it.
    pub(super) pass: &'static str,
    /// The call or the allocation the body would replace.
    pub(super) node: HirNodeId,
    /// The float mode of the function that holds the site.
    pub(super) caller_mode: FpMode,
}

impl OpenedSite {
    /// Both questions, for a pass that substitutes the arguments themselves.
    pub(super) fn admits(
        &self,
        args: &[HirExpr],
        body: CarriedFloatMode,
    ) -> Result<(), SiteRefusal> {
        self.can_repeat(args)?;
        self.keeps_the_floats_of(body)
    }

    /// `body` computes the same floats here as in its own function.
    pub(super) fn keeps_the_floats_of(&self, body: CarriedFloatMode) -> Result<(), SiteRefusal> {
        match body.holds_in(self.caller_mode) {
            true => Ok(()),
            false => Err(self.refusal(
                Blocker::FloatModesDiffer,
                "the callee computes floats under another `@float` mode than its caller",
            )),
        }
    }

    /// Each of `args` may be evaluated any number of times, or not at all: a
    /// parameter the body reads twice, or never, is substituted as often.
    fn can_repeat(&self, args: &[HirExpr]) -> Result<(), SiteRefusal> {
        match args.iter().all(HirExpr::is_pure_arith_leaf) {
            true => Ok(()),
            false => Err(self.refusal(
                Blocker::ArgumentNotDuplicable,
                "an argument is not a plain value, and the body may read its parameter \
                 more than once or not at all",
            )),
        }
    }

    fn refusal(&self, blocker: Blocker, detail: &'static str) -> SiteRefusal {
        SiteRefusal {
            pass: self.pass,
            node: self.node,
            blocker,
            detail,
        }
    }
}

/// Why a site keeps its call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct SiteRefusal {
    pass: &'static str,
    node: HirNodeId,
    blocker: Blocker,
    detail: &'static str,
}

impl SiteRefusal {
    /// File this refusal against its site, in the decision journal.
    pub(super) fn file(self) {
        record(move || Decision {
            pass: self.pass,
            function: None,
            node: Some(self.node),
            subject: Subject::Inline,
            outcome: Outcome::Declined(self.blocker),
            detail: self.detail.into(),
        });
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{FunctionId, LocalId};
    use axle_hir_core::ty::HirType;

    use axle_hir::expr::{HirCallExpr, HirCallTarget, HirExprKind};

    use axle_sema_decisions::recorder;

    use super::*;

    const PASS: &str = "an_inliner";
    const SITE: HirNodeId = HirNodeId::new(7);
    const STRICT_BODY: CarriedFloatMode = CarriedFloatMode::Only(FpMode::Strict);

    fn site(caller_mode: FpMode) -> OpenedSite {
        OpenedSite {
            pass: PASS,
            node: SITE,
            caller_mode,
        }
    }

    fn argument(kind: HirExprKind) -> HirExpr {
        HirExpr::new(HirNodeId::new(1), Span::dummy(), HirType::I32, kind)
    }

    fn plain_argument() -> HirExpr {
        argument(HirExprKind::Local(LocalId::new(0)))
    }

    fn called_argument() -> HirExpr {
        argument(HirExprKind::Call(HirCallExpr {
            target: HirCallTarget::Function(FunctionId::new(0)),
            args: vec![],
            callee_span: Span::dummy(),
            effect: Default::default(),
        }))
    }

    fn blocker_of(answer: Result<(), SiteRefusal>) -> Option<Blocker> {
        answer.err().map(|refusal| refusal.blocker)
    }

    #[test]
    fn test_admits_a_body_of_another_float_mode_is_refused() {
        let args = [plain_argument()];
        assert_eq!(
            blocker_of(site(FpMode::Contract).admits(&args, STRICT_BODY)),
            Some(Blocker::FloatModesDiffer)
        );
        assert_eq!(site(FpMode::Strict).admits(&args, STRICT_BODY), Ok(()));
        assert_eq!(
            site(FpMode::Contract).admits(&args, CarriedFloatMode::Any),
            Ok(())
        );
    }

    #[test]
    fn test_admits_an_argument_that_is_a_call_is_refused() {
        let args = [plain_argument(), called_argument()];
        assert_eq!(
            blocker_of(site(FpMode::Strict).admits(&args, STRICT_BODY)),
            Some(Blocker::ArgumentNotDuplicable)
        );
    }

    #[test]
    fn test_file_a_refusal_records_one_line_at_the_site() {
        let recording = recorder().expect("a fresh thread is not recording");
        if let Err(refusal) = site(FpMode::Contract).keeps_the_floats_of(STRICT_BODY) {
            refusal.file();
        }
        let log = recording.take();
        assert_eq!(log.len(), 1, "{log:?}");
        assert_eq!((log[0].pass, log[0].node), (PASS, Some(SITE)));
        assert_eq!(log[0].outcome, Outcome::Declined(Blocker::FloatModesDiffer));
    }
}
