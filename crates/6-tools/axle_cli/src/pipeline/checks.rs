//! Rendering the bounds-check inventory `--emit=checks` writes.
//!
//! Two sections, over the bodies a binary contains:
//!
//! | Section | One entry per | Under the entry |
//! |---|---|---|
//! | `kept` | access that keeps its guard | its length source, index sign and journal verdicts |
//! | `kept`, after them | guard outside an indexed access | what it checks |
//! | `proven` | access whose guard was dropped | the pass and the rule that dropped it |
//!
//! A guard outside an indexed access is a `realloc` copy, a bulk copy, a loop
//! precheck or a word access.
//!
//! An entry line opens with the loops around the access (`[loop 2]`), because
//! a guard costs once per iteration of every one of them, then the function,
//! the place, read or store, and the access as written — or as the HIR dump
//! prints it, for a body with no source text (the stdlib, a synthesised node).
//!
//! The kept entry lines are what a regression net compares; everything else is
//! the log, worded by the passes, and changes with them.
//!
//! A verdict is joined to its access through the access node, its receiver and
//! its index: the passes file under whichever they reason about. An access
//! whose nodes carry no verdict says so, with the ids it searched for.

use std::collections::HashMap;
use std::fmt::{self, Write as _};

use axle_diagnostics::Span;
use axle_hir_core::ids::HirNodeId;
use axle_hir_core::verdict::{BoundsCheckPolicy, HirLenSource, IndexSignedness};

use axle_hir::expr::HirExpr;
use axle_hir::pretty;
use axle_hir::program::HirProgram;
use axle_hir::query::emitted_bodies::BodyPosition;
use axle_hir::query::guard_sites::{GuardKind, GuardSite};
use axle_hir::query::indexed_accesses::{AccessKind, IndexedAccess};

use axle_sema_decisions::{Decision, Outcome, Subject};

use crate::errors::SourceIndex;

/// What the place of an entry with no source position reads as.
const NO_PLACE: &str = "-";

/// What an entry line names a function by when the program holds no such id.
const UNKNOWN_FUNCTION: &str = "?";

/// The inventory of `hir`, its verdicts read from `journal`, its entries
/// placed through `sources`.
pub(crate) fn inventory_of(
    hir: &HirProgram,
    journal: &[Decision],
    sources: &SourceIndex<'_>,
) -> String {
    let inventory = Inventory {
        hir,
        sources,
        verdicts: Verdicts::of(journal),
    };
    inventory.render()
}

/// One program's inventory and what its lines are written from.
struct Inventory<'a> {
    hir: &'a HirProgram,
    sources: &'a SourceIndex<'a>,
    verdicts: Verdicts,
}

impl Inventory<'_> {
    fn render(&self) -> String {
        let describe = |node: &HirExpr| pretty::pretty_expr(self.hir, node);
        let accesses = self.hir.indexed_accesses(describe);
        let guards = self.hir.guard_sites(describe);
        let (kept, proven): (Vec<&IndexedAccess>, Vec<&IndexedAccess>) =
            accesses.iter().partition(|access| access.keeps_its_guard());

        let mut out = String::new();
        let _ = writeln!(out, "{}", Tally::of(&accesses, &guards).header());
        let _ = writeln!(out, "## kept");
        for access in kept {
            self.write_kept_access(&mut out, access);
        }
        for guard in &guards {
            self.write_guard(&mut out, guard);
        }
        let _ = writeln!(out, "## proven");
        for access in proven {
            self.write_proven_access(&mut out, access);
        }
        out
    }

    /// A kept access: its line, what it carries, and every verdict filed for it.
    fn write_kept_access(&self, out: &mut String, access: &IndexedAccess) {
        let _ = writeln!(out, "{}", self.line(EntryLine::of_access(access)));
        let _ = writeln!(out, "    {}", AccessFacts::of(access));
        for verdict in self.verdicts.about(access) {
            let _ = writeln!(out, "    {verdict}");
        }
    }

    /// A guard outside an indexed access: its line and what it checks.
    fn write_guard(&self, out: &mut String, guard: &GuardSite) {
        let wording = GuardWording::of(guard.kind);
        let _ = writeln!(
            out,
            "{}",
            self.line(EntryLine::of_guard(guard, wording.word))
        );
        let _ = writeln!(out, "    {}", wording.checks);
    }

    /// A proven access: its line and the pass and rule that dropped its guard.
    fn write_proven_access(&self, out: &mut String, access: &IndexedAccess) {
        let check = access.check;
        let _ = writeln!(out, "{}", self.line(EntryLine::of_access(access)));
        let _ = writeln!(
            out,
            "    {:?} by {:?} ({:?})",
            check.value, check.by, check.why
        );
    }

    /// `[loop N] function place kind text`, the text being the source as
    /// written, or the HIR form for a node with no source.
    fn line(&self, entry: EntryLine<'_>) -> String {
        let function = match self.hir.try_function(entry.at.function) {
            Some(function) => function.name.as_str(),
            None => UNKNOWN_FUNCTION,
        };
        let place = self
            .sources
            .place_of(entry.span)
            .unwrap_or_else(|| NO_PLACE.to_string());
        let text = self
            .sources
            .written_at(entry.span)
            .unwrap_or_else(|| entry.description.to_string());
        let loops = entry.at.loop_depth;
        let kind = entry.kind;
        format!("[loop {loops}] {function} {place} {kind} {text}")
    }
}

/// The parts every entry line is written from.
struct EntryLine<'a> {
    at: BodyPosition,
    span: Span,
    kind: &'static str,
    description: &'a str,
}

impl<'a> EntryLine<'a> {
    fn of_access(access: &'a IndexedAccess) -> EntryLine<'a> {
        let kind = match access.kind {
            AccessKind::Read => "read",
            AccessKind::Store => "store",
        };
        EntryLine {
            at: access.at,
            span: access.span,
            kind,
            description: &access.description,
        }
    }

    fn of_guard(guard: &'a GuardSite, kind: &'static str) -> EntryLine<'a> {
        EntryLine {
            at: guard.at,
            span: guard.span,
            kind,
            description: &guard.description,
        }
    }
}

/// How the inventory names a guard outside an indexed access.
struct GuardWording {
    /// The kind word on the entry line.
    word: &'static str,
    /// The line under it: what the guard checks.
    checks: &'static str,
}

impl GuardWording {
    fn of(kind: GuardKind) -> GuardWording {
        match kind {
            GuardKind::ReallocCopy => GuardWording {
                word: "realloc-copy",
                checks: "the copy a realloc replaced, checked against both buffers",
            },
            GuardKind::BulkCopy => GuardWording {
                word: "bulk-copy",
                checks: "a bulk copy, checked once against both buffers",
            },
            GuardKind::LoopPrecheck => GuardWording {
                word: "precheck",
                checks: "the loop's accesses, checked once before it runs",
            },
            GuardKind::WordAccess => GuardWording {
                word: "word",
                checks: "a word read or write, checked against its buffer",
            },
        }
    }
}

/// What an access itself carries: where the length comes from and whether the
/// index is known non-negative, the two halves every proof starts from.
struct AccessFacts {
    length: String,
    index: &'static str,
}

impl AccessFacts {
    fn of(access: &IndexedAccess) -> AccessFacts {
        let length = match access.len_source {
            HirLenSource::Const(count) => format!("constant {count}"),
            HirLenSource::Header => "read from the header".to_string(),
            HirLenSource::Unknown => "unknown".to_string(),
        };
        let index = match access.signedness {
            IndexSignedness::KnownNonNeg => "proven non-negative",
            IndexSignedness::Signed => "sign unknown",
        };
        AccessFacts { length, index }
    }
}

impl fmt::Display for AccessFacts {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "length {}; index {}", self.length, self.index)
    }
}

/// How many accesses each policy covers, how many kept guards run in a loop,
/// and how many guards sit outside an indexed access.
#[derive(Debug, Default, PartialEq, Eq)]
struct Tally {
    kept: usize,
    kept_in_loops: usize,
    other_guards: usize,
    proven: usize,
    waived: usize,
}

impl Tally {
    fn of(accesses: &[IndexedAccess], guards: &[GuardSite]) -> Tally {
        let mut tally = Tally {
            other_guards: guards.len(),
            ..Tally::default()
        };
        for access in accesses {
            match access.check.value {
                BoundsCheckPolicy::Checked => {
                    tally.kept += 1;
                    tally.kept_in_loops += usize::from(access.at.loop_depth > 0);
                }
                BoundsCheckPolicy::Elided => tally.proven += 1,
                BoundsCheckPolicy::Waived => tally.waived += 1,
            }
        }
        tally
    }

    fn header(&self) -> String {
        format!(
            "# bounds checks — {} kept ({} in loops), {} other guards, {} proven, {} waived",
            self.kept, self.kept_in_loops, self.other_guards, self.proven, self.waived
        )
    }
}

/// The bounds-check verdicts of a journal, by the node they were filed for,
/// each worded once in the order the passes filed it.
struct Verdicts {
    by_node: HashMap<HirNodeId, Vec<String>>,
}

impl Verdicts {
    fn of(journal: &[Decision]) -> Verdicts {
        let mut by_node: HashMap<HirNodeId, Vec<String>> = HashMap::new();
        for decision in journal {
            let (Some(node), Subject::BoundsCheck) = (decision.node, decision.subject) else {
                continue;
            };
            let line = match decision.outcome {
                Outcome::Declined(blocker) => format!(
                    "refused: {} {blocker:?} — {}: {}",
                    decision.pass,
                    blocker.what_would_unblock(),
                    decision.detail
                ),
                Outcome::Applied(reason) => {
                    format!("knows: {} {reason:?}: {}", decision.pass, decision.detail)
                }
                Outcome::PassChangedProgram => {
                    format!("changed: {}: {}", decision.pass, decision.detail)
                }
            };
            let lines = by_node.entry(node).or_default();
            if !lines.contains(&line) {
                lines.push(line);
            }
        }
        Verdicts { by_node }
    }

    /// Every verdict filed under one of the access's nodes, or the one line
    /// naming the nodes searched when there is none.
    fn about(&self, access: &IndexedAccess) -> Vec<String> {
        let found: Vec<String> = access
            .nodes()
            .iter()
            .filter_map(|node| self.by_node.get(node))
            .flatten()
            .cloned()
            .collect();
        match found.is_empty() {
            true => {
                let [at, receiver, index] = access.nodes().map(|node| node.0);
                vec![format!(
                    "no verdict filed for nodes {at} (access), {receiver} (receiver), {index} (index)"
                )]
            }
            false => found,
        }
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::SourceId;
    use axle_hir_core::ids::LocalId;
    use axle_hir_core::stamp::{PassId, Reason, Stamped};
    use axle_hir_core::tables::builtins;
    use axle_hir_core::ty::HirType;

    use axle_hir::expr::{CallEffect, HirCallExpr, HirCallTarget, HirExprKind, HirIndexExpr};
    use axle_hir::program::HirFunction;
    use axle_hir::stmt::HirBlock;

    use axle_sema_decisions::Blocker;

    use super::*;

    /// `xs[i]` sits on the second line of [`SOURCE`], at [`ACCESS_START`].
    const SOURCE: &str = "fn f() {\n  return xs[i];\n}\n";
    const ACCESS_START: u32 = 18;
    const ACCESS_END: u32 = 23;
    const KEPT: u32 = 5;
    const RECEIVER: u32 = 3;
    const INDEX: u32 = 4;
    const PROVEN: u32 = 6;
    const CONSTANT_LENGTH: u64 = 8;

    fn local(node: u32, id: u32) -> Box<HirExpr> {
        Box::new(HirExpr::new(
            HirNodeId::new(node),
            Span::dummy(),
            HirType::I64,
            HirExprKind::Local(LocalId::new(id)),
        ))
    }

    fn index(id: u32, span: Span, check: Stamped<BoundsCheckPolicy>) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(id),
            span,
            HirType::I64,
            HirExprKind::Index(HirIndexExpr {
                receiver: local(RECEIVER, 0),
                idx: local(INDEX, 1),
                idx_signedness: Default::default(),
                check,
                len_source: HirLenSource::Const(CONSTANT_LENGTH),
                bytes: Default::default(),
            }),
        )
    }

    /// `f` returns the guarded `xs[i]`; `g` returns a proven access with no
    /// source position.
    fn program() -> HirProgram {
        let proven = Stamped::new(
            BoundsCheckPolicy::Elided,
            PassId::Range,
            Reason::StaticRangeBelowLength,
        );
        let kept_span = Span::with_source(SourceId::new(0), ACCESS_START, ACCESS_END);
        let mut program = HirProgram::default();
        for (name, access) in [
            ("f", index(KEPT, kept_span, Default::default())),
            ("g", index(PROVEN, Span::dummy(), proven)),
        ] {
            let mut body = HirBlock::new(Vec::new(), Span::dummy());
            body.result = Some(Box::new(access));
            program.push_function(HirFunction {
                name: name.into(),
                body,
                ..Default::default()
            });
        }
        program
    }

    fn verdict(node: u32, outcome: Outcome) -> Decision {
        Decision {
            pass: "relational",
            function: None,
            node: Some(HirNodeId::new(node)),
            subject: Subject::BoundsCheck,
            outcome,
            detail: "i < len(xs)".to_string(),
        }
    }

    #[test]
    fn test_render_joins_a_verdict_filed_under_the_receiver_or_the_index() {
        let sources = SourceIndex::single("dir/bench.axle", SOURCE);
        let refused = Outcome::Declined(Blocker::NoUpperRelation);
        let known = Outcome::Applied(Reason::StaticRangeBelowLength);
        let journal = [
            verdict(RECEIVER, refused),
            verdict(RECEIVER, refused),
            verdict(INDEX, known),
        ];
        let text = inventory_of(&program(), &journal, &sources);
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(
            lines[0],
            "# bounds checks — 1 kept (0 in loops), 0 other guards, 1 proven, 0 waived"
        );
        assert_eq!(lines[1], "## kept");
        assert_eq!(lines[2], "[loop 0] f bench.axle:2 read xs[i]");
        assert_eq!(lines[3], "    length constant 8; index sign unknown");
        assert!(lines[4].starts_with("    refused: relational NoUpperRelation — "));
        assert!(lines[5].starts_with("    knows: relational StaticRangeBelowLength: "));
        assert_eq!(lines[6], "## proven", "a repeated verdict is printed once");
    }

    #[test]
    fn test_render_places_a_proven_access_with_no_source_by_its_hir_form() {
        let sources = SourceIndex::single("bench.axle", SOURCE);
        let text = inventory_of(&program(), &[], &sources);
        let proven: Vec<&str> = text.lines().skip_while(|l| *l != "## proven").collect();
        assert!(proven[1].starts_with("[loop 0] g - read "), "{text}");
        assert_eq!(proven[2], "    Elided by Range (StaticRangeBelowLength)");
    }

    #[test]
    fn test_render_names_the_nodes_it_searched_when_no_verdict_was_filed() {
        let sources = SourceIndex::single("bench.axle", SOURCE);
        let text = inventory_of(&program(), &[], &sources);
        assert_eq!(
            text.lines().nth(4),
            Some("    no verdict filed for nodes 5 (access), 3 (receiver), 4 (index)")
        );
    }

    /// Reddens when the inventory lists `Index` accesses alone: a checked word
    /// read keeps a trap in the IR and must show among the kept guards.
    #[test]
    fn test_render_lists_a_guard_outside_an_indexed_access() {
        let id = builtins::id_for("word_get_u16_le").expect("the word builtin is registered");
        let call = HirExpr::new(
            HirNodeId::new(KEPT),
            Span::dummy(),
            HirType::I64,
            HirExprKind::Call(HirCallExpr {
                target: HirCallTarget::Builtin(id),
                args: Vec::new(),
                callee_span: Span::dummy(),
                effect: CallEffect::default(),
            }),
        );
        let mut body = HirBlock::new(Vec::new(), Span::dummy());
        body.result = Some(Box::new(call));
        let mut program = HirProgram::default();
        program.push_function(HirFunction {
            name: "w".into(),
            body,
            ..Default::default()
        });
        let text = inventory_of(&program, &[], &SourceIndex::single("bench.axle", SOURCE));
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(
            lines[0],
            "# bounds checks — 0 kept (0 in loops), 1 other guards, 0 proven, 0 waived"
        );
        assert!(lines[2].starts_with("[loop 0] w - word "), "{text}");
        assert_eq!(
            lines[3],
            "    a word read or write, checked against its buffer"
        );
    }
}
