//! What one node of a body's flow graph does to the storages the body makes, in
//! the order it runs.
//!
//! Every value is read with the use the code around it makes of it ([`Use`]):
//! bound to a name, looked at, or given away. Where a name is read decides
//! nothing by itself, so a construct this walk has no rule for gives away what
//! it reads. That is the silent direction: a storage given away is accused of
//! nothing.
//!
//! Entry: the finished body, one [`Part`] at a time. Exit: a list of [`Effect`]s,
//! or a refusal of the whole body for control flow the graph does not show.

mod flags;
mod model;
mod statements;
mod values;

use std::mem;

use axle_hir_core::ids::LocalId;

use axle_hir::expr::{CaptureSource, HirExpr};
use axle_hir::program::HirFunction;
use axle_hir::stmt::{HirStmt, HirStmtKind};
use axle_hir::visitor::{walk_hir_pattern, HirVisit};

use axle_sema_facts::cfg::descent::{Descend, Part};

use crate::hir_analyses::memory::CalleeReturns;

use flags::FlaggedNames;

pub(super) use model::{Effect, Leaves, NodeEffects, Place, Places, ReleaseId, SiteId};

/// What the code around a value does with it.
#[derive(Clone, Copy)]
enum Use {
    /// Gives it this name.
    Named(LocalId),
    /// Reads it and keeps nothing.
    LookedAt,
    /// Stores it, returns it, or does something this walk has no rule for.
    GivenAway,
}

/// The walk of one body.
pub(super) struct EffectWalk<'a> {
    returns: CalleeReturns<'a>,
    flagged: FlaggedNames,
    places: Places,
    effects: Vec<Effect>,
    walked: Walked,
}

/// Whether everything the walk met is something it can follow.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Walked {
    Whole,
    InPart,
}

impl<'a> EffectWalk<'a> {
    pub(super) fn new(function: &HirFunction, returns: CalleeReturns<'a>) -> Self {
        Self {
            returns,
            flagged: FlaggedNames::of(function),
            places: Places::default(),
            effects: Vec::new(),
            walked: Walked::Whole,
        }
    }

    /// Where the body makes and releases storage, or `None` when part of it was
    /// not followed.
    pub(super) fn into_places(self) -> Option<Places> {
        match self.walked {
            Walked::Whole => Some(self.places),
            Walked::InPart => None,
        }
    }

    /// The effects of what `walk` visits, kept apart from those before it.
    fn apart(&mut self, walk: impl FnOnce(&mut Self)) -> Vec<Effect> {
        let before = mem::take(&mut self.effects);
        walk(self);
        mem::replace(&mut self.effects, before)
    }

    fn one_of(&mut self, arms: Vec<Vec<Effect>>) {
        if arms.iter().any(|arm| !arm.is_empty()) {
            self.effects.push(Effect::OneOf { arms });
        }
    }
}

impl HirVisit for EffectWalk<'_> {
    fn visit_expr(&mut self, expr: &HirExpr) {
        self.value(expr, Use::GivenAway);
    }

    fn visit_capture_source(&mut self, source: &CaptureSource) {
        match source {
            CaptureSource::Local(local) => self.read(*local, Use::GivenAway),
            CaptureSource::Param(_) | CaptureSource::SelfRecv => {}
        }
    }
}

impl Descend for EffectWalk<'_> {
    type Node = NodeEffects;

    fn node(&mut self, part: Part<'_>) -> NodeEffects {
        let effects = self.apart(|walk| match part {
            Part::Stmt(stmt) => walk.straight(stmt),
            Part::Expr(value) => walk.value(value, Use::LookedAt),
            Part::Tail(value) => walk.value(value, Use::GivenAway),
            Part::Pattern(pattern) => walk_hir_pattern(walk, pattern),
            Part::Synthetic => {}
        });
        NodeEffects {
            effects,
            leaves: match part {
                Part::Stmt(stmt) if matches!(stmt.kind, HirStmtKind::Throw(_)) => Leaves::Raising,
                Part::Stmt(_)
                | Part::Expr(_)
                | Part::Tail(_)
                | Part::Pattern(_)
                | Part::Synthetic => Leaves::Normally,
            },
        }
    }

    /// A handler is entered from the middle of a node, with the releases of a
    /// replay list this walk does not read.
    fn admits(&mut self, stmt: &HirStmt) -> bool {
        !matches!(stmt.kind, HirStmtKind::TryCatch(_))
    }
}
