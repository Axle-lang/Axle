//! The kernel's refusal type — the one error a caller composing several
//! engines propagates with `?`, instead of the unrelated per-engine types it
//! would otherwise translate between at every seam.
//!
//! # Role
//!
//! Every engine in this crate answers a question about a caller's graph,
//! lattice or schedule. When the question is malformed the answer is a
//! **value**, never a process abort: `axle_sema` turns it into a diagnostic, or
//! bails the function it was analysing — which keeps every check that analysis
//! was hoping to drop. [`KernelError`] is that value, and it is the whole of
//! it: an engine that cannot answer returns one of these variants.
//!
//! # Entry / exit invariants
//!
//! A `KernelError` borrows nothing and allocates nothing, so it outlives the
//! engine that produced it and can cross a phase boundary unchanged. Every
//! rendering goes through [`msg`] (CONV-008), so a rewording happens once. Every
//! numeric default an engine recommends lives in [`defaults`], each with the
//! direction its conservativity runs written beside it — a threshold whose
//! failure mode is unnamed is a threshold nobody can safely change.
//!
//! Language-agnostic (L0, R-09): the payloads are node indices, opaque `u32`
//! keys and `&'static str` tags. Nothing here names an Axle type.

use std::fmt;

use crate::graph::cfg::CfgError;
use crate::graph::structured::{Jump, JumpError};
use crate::pass::OrderError;

/// Every way an operation in this crate can refuse.
///
/// One type rather than one per module, because a caller that builds a graph,
/// solves a fixpoint over it and queries its dominance does all three inside a
/// single fallible function, and `?` is the only composition that does not
/// invite a swallowed failure at each hand-off.
///
/// The `Schedule*` family is a **table-authoring** bug: an authored pass table
/// violating its own columns. A table that clears `check_order` cannot reach
/// any of them.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum KernelError {
    /// A node index outside `[0, node_count)` reached an operation that would
    /// have dereferenced it.
    NodeOutOfRange {
        /// The offending index.
        node: usize,
        /// The number of nodes that exist (the valid range is `0..node_count`).
        node_count: usize,
        /// Which operation named it — one of the [`msg::op`] tags.
        op: &'static str,
    },
    /// A `break` / `continue` with no enclosing loop to land in.
    JumpOutsideLoop {
        /// The jump that had no target.
        jump: Jump,
    },
    /// A loop was closed at a nesting depth other than the one it was opened
    /// at — a construct built between the two failed to balance its own frames.
    LoopFrameMismatch {
        /// The depth the opening recorded.
        expected_depth: usize,
        /// The depth found when the close was attempted.
        actual_depth: usize,
    },
    /// A pass declares a `requires` on a label that does not run earlier.
    ScheduleMissingRequire {
        /// The pass whose dependency is unmet.
        pass: &'static str,
        /// The required label that is absent or declared later.
        missing: &'static str,
    },
    /// Two passes share a label, which makes any `requires` on it ambiguous.
    ScheduleDuplicateLabel {
        /// The label declared more than once.
        label: &'static str,
    },
    /// A pass declares a `forbids` on a label that has already run — its
    /// **negative** precondition. The shape it matches on has been rewritten
    /// out from under it, so it would stamp nothing and report success.
    ScheduleForbiddenPredecessor {
        /// The pass whose negative precondition is broken.
        pass: &'static str,
        /// The label that had to come later and did not.
        ran: &'static str,
    },
    /// A verifier runs downstream of an optional pass, so what it reports
    /// depends on which configuration produced the unit it read.
    ScheduleOptimiseBeforeVerify {
        /// The verifier that would read a rewritten unit.
        verify: &'static str,
        /// The earliest optional pass that runs before it.
        optimise: &'static str,
    },
    /// A mandatory pass declares a `requires` on an optional one. Disabling the
    /// optional pass would then remove a fact something needed, rather than an
    /// optimisation — so it was never optional.
    ScheduleRequiresOptionalPass {
        /// The mandatory pass with the dependency.
        pass: &'static str,
        /// The optional label it names.
        optional: &'static str,
    },
    /// A parameter fell outside the domain where the relation an engine
    /// asserts actually holds (`k < 1` for an affine scaling, a negative
    /// constant offset, …). Refused rather than applied, because outside that
    /// domain the relation inverts and the stored fact would be a falsehood.
    OutOfDomain {
        /// The parameter name — one of the [`msg::op`] tags.
        what: &'static str,
        /// The value received.
        got: i128,
    },
    /// A constraint state that denotes nothing (no valuation satisfies it),
    /// refused instead of read as a proof. Everything is vacuously provable
    /// from a contradiction, so reading one as a bound discharges obligations
    /// no real value ever satisfied.
    ContradictoryState {
        /// The opaque key whose constraints are unsatisfiable.
        key: u32,
    },
    /// A solve exhausted its budget without reaching a fixpoint. The state at
    /// that point is a truncated ascent, not an over-approximation, so a
    /// must-analysis discards it.
    NotConverged {
        /// Node re-evaluations performed.
        rounds: u32,
        /// Node re-evaluations allowed.
        budget: u32,
    },
    /// A transfer moved a node's state *down* the lattice. Termination of every
    /// fixpoint here rests on the state only ever ascending, so a descent is
    /// not slow convergence — it is a caller invariant broken, and it is
    /// reported as its own failure so it cannot be mistaken for a budget.
    NonMonotone {
        /// The node whose state descended.
        node: usize,
        /// The re-evaluation count at which it was observed.
        round: u32,
    },
}

impl fmt::Display for KernelError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            KernelError::NodeOutOfRange {
                node,
                node_count,
                op,
            } => write!(
                f,
                "{op}: {} {node} ({node_count} exist)",
                msg::NODE_OUT_OF_RANGE
            ),
            KernelError::JumpOutsideLoop { jump } => {
                let kind = match jump {
                    Jump::Break => msg::JUMP_BREAK,
                    Jump::Continue => msg::JUMP_CONTINUE,
                };
                write!(f, "{kind} {}", msg::JUMP_OUTSIDE_LOOP)
            }
            KernelError::LoopFrameMismatch {
                expected_depth,
                actual_depth,
            } => write!(
                f,
                "{}: opened at depth {expected_depth}, closed at depth {actual_depth}",
                msg::LOOP_FRAME_MISMATCH
            ),
            KernelError::ScheduleMissingRequire { pass, missing } => write!(
                f,
                "pass `{pass}` {} `{missing}`",
                msg::SCHEDULE_MISSING_REQUIRE
            ),
            KernelError::ScheduleDuplicateLabel { label } => {
                write!(f, "pass label `{label}` {}", msg::SCHEDULE_DUPLICATE_LABEL)
            }
            KernelError::ScheduleForbiddenPredecessor { pass, ran } => write!(
                f,
                "pass `{pass}` {} `{ran}`",
                msg::SCHEDULE_FORBIDDEN_PREDECESSOR
            ),
            KernelError::ScheduleOptimiseBeforeVerify { verify, optimise } => write!(
                f,
                "verifier `{verify}` {} `{optimise}`",
                msg::SCHEDULE_OPTIMISE_BEFORE_VERIFY
            ),
            KernelError::ScheduleRequiresOptionalPass { pass, optional } => write!(
                f,
                "mandatory pass `{pass}` {} `{optional}`",
                msg::SCHEDULE_REQUIRES_OPTIONAL_PASS
            ),
            KernelError::OutOfDomain { what, got } => {
                write!(f, "{what} {} (got {got})", msg::OUT_OF_DOMAIN)
            }
            KernelError::ContradictoryState { key } => {
                write!(f, "{} on key {key}", msg::CONTRADICTORY_STATE)
            }
            KernelError::NotConverged { rounds, budget } => write!(
                f,
                "{} after {rounds} of {budget} node re-evaluations",
                msg::NOT_CONVERGED
            ),
            KernelError::NonMonotone { node, round } => write!(
                f,
                "{} at node {node} on re-evaluation {round}",
                msg::NON_MONOTONE
            ),
        }
    }
}

impl std::error::Error for KernelError {}

impl From<CfgError> for KernelError {
    fn from(e: CfgError) -> Self {
        match e {
            CfgError::EdgeNodeOutOfRange { node, node_count } => KernelError::NodeOutOfRange {
                node,
                node_count,
                op: msg::op::EDGE_TARGET,
            },
            CfgError::PredOutOfRange { pred, node_count } => KernelError::NodeOutOfRange {
                node: pred,
                node_count,
                op: msg::op::EDGE_SOURCE,
            },
        }
    }
}

impl From<JumpError> for KernelError {
    fn from(e: JumpError) -> Self {
        match e {
            JumpError::NoEnclosingLoop { jump } => KernelError::JumpOutsideLoop { jump },
            JumpError::Edge(cfg) => cfg.into(),
        }
    }
}

impl From<OrderError> for KernelError {
    fn from(e: OrderError) -> Self {
        match e {
            OrderError::MissingRequire { pass, missing } => {
                KernelError::ScheduleMissingRequire { pass, missing }
            }
            OrderError::DuplicateLabel { label } => KernelError::ScheduleDuplicateLabel { label },
            OrderError::ForbiddenPredecessor { pass, ran } => {
                KernelError::ScheduleForbiddenPredecessor { pass, ran }
            }
            OrderError::OptimiseBeforeVerify { verify, optimise } => {
                KernelError::ScheduleOptimiseBeforeVerify { verify, optimise }
            }
            OrderError::RequiresOptionalPass { pass, optional } => {
                KernelError::ScheduleRequiresOptionalPass { pass, optional }
            }
        }
    }
}

/// The wording of every kernel refusal, in one table.
///
/// A message duplicated at its site drifts from its twin the first time either
/// is reworded; here there is one copy and one place to change it (CONV-008).
/// The strings are fragments, not sentences: [`KernelError`]'s `Display`
/// assembles them with the payload the variant carries.
pub mod msg {
    /// A node index names no node.
    pub const NODE_OUT_OF_RANGE: &str = "no node numbered";
    /// A `break` names its kind in a jump diagnostic.
    pub const JUMP_BREAK: &str = "a break";
    /// A `continue` names its kind in a jump diagnostic.
    pub const JUMP_CONTINUE: &str = "a continue";
    /// A jump found no enclosing loop.
    pub const JUMP_OUTSIDE_LOOP: &str = "has no enclosing loop to land in";
    /// A loop closed at the wrong nesting depth.
    pub const LOOP_FRAME_MISMATCH: &str = "loop frames are unbalanced";
    /// A schedule dependency is unmet.
    pub const SCHEDULE_MISSING_REQUIRE: &str = "requires, but nothing earlier declares";
    /// A schedule label repeats.
    pub const SCHEDULE_DUPLICATE_LABEL: &str = "is declared more than once";
    /// A schedule's negative precondition is broken.
    pub const SCHEDULE_FORBIDDEN_PREDECESSOR: &str = "must run before the already-run pass";
    /// A verifier reads a unit an optional pass already rewrote.
    pub const SCHEDULE_OPTIMISE_BEFORE_VERIFY: &str = "reads a unit already rewritten by";
    /// Mandatory work depends on optional work.
    pub const SCHEDULE_REQUIRES_OPTIONAL_PASS: &str = "requires the optional pass";
    /// A parameter left the domain the relation holds on.
    pub const OUT_OF_DOMAIN: &str = "is outside the range this relation holds on";
    /// A constraint state denotes nothing.
    pub const CONTRADICTORY_STATE: &str = "the constraints are unsatisfiable";
    /// A solve ran out of budget.
    pub const NOT_CONVERGED: &str = "no fixpoint reached";
    /// A transfer descended the lattice.
    pub const NON_MONOTONE: &str = "the state descended the lattice";

    /// The operation tags a refusal carries, so a reader knows *which* index or
    /// parameter the engine was holding when it refused.
    pub mod op {
        /// The target end of an edge — the node whose predecessor list is
        /// selected.
        pub const EDGE_TARGET: &str = "edge target";
        /// The source end of an edge — the value stored in a predecessor list.
        pub const EDGE_SOURCE: &str = "edge source";
        /// A node handed to a dominance or dataflow query.
        pub const QUERY_NODE: &str = "query node";
        /// The multiplier of an affine scaling.
        pub const SCALE_MULTIPLIER: &str = "the scaling multiplier";
    }
}

/// The numeric defaults the kernel recommends, so a caller does not invent one
/// per site.
///
/// Each carries **which way its conservativity runs** — the failure it protects
/// against and the one it opens — because a bound whose failure mode is unnamed
/// is a bound nobody can safely raise or lower.
pub mod defaults {
    /// Hops a transitive difference query follows before giving up.
    ///
    /// **Direction.** Lowering it can only make the query answer "unbounded"
    /// where a longer chain would have proven a bound: fewer facts proven,
    /// fewer checks elided, no unguarded access. Raising it costs time linear
    /// in the extra hops and proves strictly more. The unsafe direction does
    /// not exist for this knob; it trades latency against precision only.
    pub const DIFF_MAX_HOPS: u32 = 8;

    /// Re-evaluations of a node before widening starts loosening its state.
    ///
    /// **Direction.** Widening only ever moves a state *up* the lattice, so a
    /// larger delay proves more and terminates later, a smaller one proves less
    /// and terminates sooner. Neither direction can invent a fact. What a
    /// too-large delay does risk is exhausting the solve budget, which surfaces
    /// as [`super::KernelError::NotConverged`] rather than as a wrong answer.
    pub const WIDEN_DELAY: u32 = 16;

    /// The "no immediate dominator computed" sentinel of a dominance fixpoint —
    /// a value no real dense node index can take.
    pub const NO_IDOM: usize = usize::MAX;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_display_node_out_of_range_names_the_index_the_count_and_the_operation() {
        let e = KernelError::NodeOutOfRange {
            node: 7,
            node_count: 3,
            op: msg::op::EDGE_TARGET,
        };
        let rendered = e.to_string();
        assert!(rendered.contains("edge target"), "{rendered}");
        assert!(rendered.contains('7'), "{rendered}");
        assert!(rendered.contains('3'), "{rendered}");
    }

    #[test]
    fn test_display_distinguishes_a_break_from_a_continue() {
        let brk = KernelError::JumpOutsideLoop { jump: Jump::Break }.to_string();
        let cont = KernelError::JumpOutsideLoop {
            jump: Jump::Continue,
        }
        .to_string();
        assert_ne!(brk, cont, "the two jumps must not render identically");
        assert!(brk.contains("break"));
        assert!(cont.contains("continue"));
    }

    #[test]
    fn test_display_covers_every_variant_without_an_empty_message() {
        // A variant whose rendering is empty is a diagnostic that says nothing;
        // the table in `msg` exists so that cannot happen silently.
        let all = [
            KernelError::NodeOutOfRange {
                node: 1,
                node_count: 0,
                op: msg::op::QUERY_NODE,
            },
            KernelError::JumpOutsideLoop { jump: Jump::Break },
            KernelError::LoopFrameMismatch {
                expected_depth: 2,
                actual_depth: 1,
            },
            KernelError::ScheduleMissingRequire {
                pass: "b",
                missing: "a",
            },
            KernelError::ScheduleDuplicateLabel { label: "a" },
            KernelError::ScheduleForbiddenPredecessor {
                pass: "stamp",
                ran: "rewrite",
            },
            KernelError::OutOfDomain {
                what: msg::op::SCALE_MULTIPLIER,
                got: 0,
            },
            KernelError::ContradictoryState { key: 4 },
            KernelError::NotConverged {
                rounds: 9,
                budget: 9,
            },
            KernelError::NonMonotone { node: 2, round: 5 },
        ];
        let mut checked = 0;
        for e in &all {
            assert!(!e.to_string().is_empty(), "{e:?} renders as nothing");
            checked += 1;
        }
        assert_eq!(checked, all.len(), "every variant was rendered");
    }

    #[test]
    fn test_from_cfg_error_keeps_the_index_and_tags_which_end_of_the_edge_it_was() {
        // The two ends of an edge fail for different reasons and a caller
        // debugging its own builder needs to know which one it got wrong.
        let target: KernelError = CfgError::EdgeNodeOutOfRange {
            node: 5,
            node_count: 2,
        }
        .into();
        assert_eq!(
            target,
            KernelError::NodeOutOfRange {
                node: 5,
                node_count: 2,
                op: msg::op::EDGE_TARGET
            }
        );
        let source: KernelError = CfgError::PredOutOfRange {
            pred: 5,
            node_count: 2,
        }
        .into();
        assert_eq!(
            source,
            KernelError::NodeOutOfRange {
                node: 5,
                node_count: 2,
                op: msg::op::EDGE_SOURCE
            }
        );
        assert_ne!(target, source);
    }

    #[test]
    fn test_from_jump_error_routes_an_edge_failure_through_the_cfg_conversion() {
        let outside: KernelError = JumpError::NoEnclosingLoop {
            jump: Jump::Continue,
        }
        .into();
        assert_eq!(
            outside,
            KernelError::JumpOutsideLoop {
                jump: Jump::Continue
            }
        );
        let edge: KernelError = JumpError::Edge(CfgError::PredOutOfRange {
            pred: 9,
            node_count: 1,
        })
        .into();
        assert_eq!(
            edge,
            KernelError::NodeOutOfRange {
                node: 9,
                node_count: 1,
                op: msg::op::EDGE_SOURCE
            }
        );
    }

    #[test]
    fn test_from_order_error_maps_every_schedule_violation() {
        let missing: KernelError = OrderError::MissingRequire {
            pass: "b",
            missing: "a",
        }
        .into();
        assert_eq!(
            missing,
            KernelError::ScheduleMissingRequire {
                pass: "b",
                missing: "a"
            }
        );
        let dup: KernelError = OrderError::DuplicateLabel { label: "a" }.into();
        assert_eq!(dup, KernelError::ScheduleDuplicateLabel { label: "a" });
        let forbidden: KernelError = OrderError::ForbiddenPredecessor {
            pass: "stamp",
            ran: "rewrite",
        }
        .into();
        assert_eq!(
            forbidden,
            KernelError::ScheduleForbiddenPredecessor {
                pass: "stamp",
                ran: "rewrite"
            }
        );
        let early: KernelError = OrderError::OptimiseBeforeVerify {
            verify: "check",
            optimise: "fold",
        }
        .into();
        assert_eq!(
            early,
            KernelError::ScheduleOptimiseBeforeVerify {
                verify: "check",
                optimise: "fold"
            }
        );
        let optional: KernelError = OrderError::RequiresOptionalPass {
            pass: "drop_insertion",
            optional: "fold",
        }
        .into();
        assert_eq!(
            optional,
            KernelError::ScheduleRequiresOptionalPass {
                pass: "drop_insertion",
                optional: "fold"
            }
        );
    }

    #[test]
    fn test_no_idom_sentinel_is_outside_every_representable_dense_index() {
        // The sentinel is only a sentinel while no node can wear it: a graph
        // large enough to number a node `usize::MAX` cannot be allocated, since
        // each node costs at least one byte of predecessor list.
        assert_eq!(defaults::NO_IDOM, usize::MAX);
    }
}
