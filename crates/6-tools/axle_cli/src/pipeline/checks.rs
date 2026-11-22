//! Rendering the bounds-check inventory `--emit=checks` writes.
//!
//! Two sections, over the bodies a binary contains:
//!
//! | Section | One entry per | Under the entry |
//! |---|---|---|
//! | `kept` | access that keeps its guard | the length source and index sign stamped on it, the refusals and the facts the journal filed for it |
//! | `kept`, after the accesses | guard outside an indexed access (a `realloc` copy, a bulk copy, a loop precheck, a word access) | what it checks |
//! | `proven` | access whose guard was dropped | the pass and the rule that dropped it |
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
use std::fmt::Write as _;
use std::path::Path;

use axle_diagnostics::Span;
use axle_hir::decision::{Decision, Outcome, Subject};
use axle_hir::query::guard_sites::{GuardKind, GuardSite};
use axle_hir::query::indexed_accesses::{AccessKind, IndexedAccess};
use axle_hir::{
    BoundsCheckPolicy, FunctionId, HirLenSource, HirNodeId, HirProgram, IndexSignedness,
};
use axle_sema::pretty;

use crate::errors::SourceIndex;

/// What the place of an access with no source position reads as.
const NO_PLACE: &str = "-";

/// The inventory of `hir`, its verdicts read from `journal`, its accesses
/// placed through `sources`.
pub(crate) fn render(hir: &HirProgram, journal: &[Decision], sources: &SourceIndex<'_>) -> String {
    let accesses = hir.indexed_accesses(|e| pretty::pretty_expr(hir, e));
    let guards = hir.guard_sites(|e| pretty::pretty_expr(hir, e));
    let verdicts = Verdicts::of(journal);
    let mut out = String::new();
    let _ = writeln!(out, "{}", Tally::of(&accesses, &guards).header());
    let _ = writeln!(out, "## kept");
    for access in accesses.iter().filter(|a| is_kept(a)) {
        let _ = writeln!(out, "{}", entry(hir, access, sources));
        let _ = writeln!(out, "    {}", stamped_facts(access));
        for line in verdicts.about(access) {
            let _ = writeln!(out, "    {line}");
        }
    }
    for guard in &guards {
        let _ = writeln!(out, "{}", guard_entry(hir, guard, sources));
        let _ = writeln!(out, "    {}", guard_reason(guard.kind));
    }
    let _ = writeln!(out, "## proven");
    for access in accesses.iter().filter(|a| !is_kept(a)) {
        let _ = writeln!(out, "{}", entry(hir, access, sources));
        let _ = writeln!(
            out,
            "    {:?} by {:?} ({:?})",
            access.check.value, access.check.by, access.check.why
        );
    }
    out
}

fn is_kept(access: &IndexedAccess) -> bool {
    match access.check.value {
        BoundsCheckPolicy::Checked => true,
        BoundsCheckPolicy::Elided | BoundsCheckPolicy::Waived => false,
    }
}

/// The entry line of one access.
fn entry(hir: &HirProgram, access: &IndexedAccess, sources: &SourceIndex<'_>) -> String {
    let kind = match access.kind {
        AccessKind::Read => "read",
        AccessKind::Store => "store",
    };
    EntryLine {
        function: access.function,
        span: access.span,
        loop_depth: access.loop_depth,
        kind,
        description: &access.description,
    }
    .render(hir, sources)
}

/// The entry line of one guard outside an indexed access.
fn guard_entry(hir: &HirProgram, guard: &GuardSite, sources: &SourceIndex<'_>) -> String {
    let kind = match guard.kind {
        GuardKind::ReallocCopy => "realloc-copy",
        GuardKind::BulkCopy => "bulk-copy",
        GuardKind::LoopPrecheck => "precheck",
        GuardKind::WordAccess => "word",
    };
    EntryLine {
        function: guard.function,
        span: guard.span,
        loop_depth: guard.loop_depth,
        kind,
        description: &guard.description,
    }
    .render(hir, sources)
}

/// What a guard outside an indexed access checks.
fn guard_reason(kind: GuardKind) -> &'static str {
    match kind {
        GuardKind::ReallocCopy => "the copy a realloc replaced, checked against both buffers",
        GuardKind::BulkCopy => "a bulk copy, checked once against both buffers",
        GuardKind::LoopPrecheck => "the loop's accesses, checked once before it runs",
        GuardKind::WordAccess => "a word read or write, checked against its buffer",
    }
}

/// The parts every entry line is written from.
struct EntryLine<'a> {
    function: FunctionId,
    span: Span,
    loop_depth: u32,
    kind: &'static str,
    description: &'a str,
}

impl EntryLine<'_> {
    /// `[loop N] function place kind text`, the text being the source as
    /// written, or the HIR form for a node with no source.
    fn render(&self, hir: &HirProgram, sources: &SourceIndex<'_>) -> String {
        let function = hir
            .try_function(self.function)
            .map_or("?", |f| f.name.as_str());
        let written = match has_source(self.span) {
            true => sources.excerpt(self.span),
            false => None,
        };
        let text = written
            .map(|text| text.split_whitespace().collect::<Vec<_>>().join(" "))
            .filter(|text| !text.is_empty())
            .unwrap_or_else(|| self.description.to_string());
        format!(
            "[loop {}] {function} {} {} {text}",
            self.loop_depth,
            place(self.span, sources),
            self.kind
        )
    }
}

/// Whether `span` points into a file the compilation read.
fn has_source(span: Span) -> bool {
    span.is_source() && !span.source().is_anonymous()
}

/// `file:line` of `span`, or [`NO_PLACE`] for a node with no source.
fn place(span: Span, sources: &SourceIndex<'_>) -> String {
    if !has_source(span) {
        return NO_PLACE.to_string();
    }
    let (path, line) = sources.locate(span);
    let file = Path::new(path)
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or(path);
    match line {
        Some(line) => format!("{file}:{line}"),
        None => file.to_string(),
    }
}

/// What the access itself carries: where the length comes from and whether
/// the index is known non-negative — the two halves every proof starts from.
fn stamped_facts(access: &IndexedAccess) -> String {
    let length = match access.len_source {
        HirLenSource::Const(n) => format!("constant {n}"),
        HirLenSource::Header => "read from the header".to_string(),
        HirLenSource::Unknown => "unknown".to_string(),
    };
    let index = match access.signedness {
        IndexSignedness::KnownNonNeg => "proven non-negative",
        IndexSignedness::Signed => "sign unknown",
    };
    format!("length {length}; index {index}")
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
                    tally.kept_in_loops += usize::from(access.loop_depth > 0);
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
    use axle_hir::decision::Blocker;
    use axle_hir::{
        HirBlock, HirExpr, HirExprKind, HirFunction, HirIndexExpr, HirType, LocalId, PassId,
        Reason, Stamped,
    };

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
        let text = render(&program(), &journal, &sources);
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
        let text = render(&program(), &[], &sources);
        let proven: Vec<&str> = text.lines().skip_while(|l| *l != "## proven").collect();
        assert!(proven[1].starts_with("[loop 0] g - read "), "{text}");
        assert_eq!(proven[2], "    Elided by Range (StaticRangeBelowLength)");
    }

    #[test]
    fn test_render_names_the_nodes_it_searched_when_no_verdict_was_filed() {
        let sources = SourceIndex::single("bench.axle", SOURCE);
        let text = render(&program(), &[], &sources);
        assert_eq!(
            text.lines().nth(4),
            Some("    no verdict filed for nodes 5 (access), 3 (receiver), 4 (index)")
        );
    }

    /// Reddens when the inventory lists `Index` accesses alone: a checked word
    /// read keeps a trap in the IR and must show among the kept guards.
    #[test]
    fn test_render_lists_a_guard_outside_an_indexed_access() {
        use axle_hir::{builtins, CallEffect, HirCallExpr, HirCallTarget};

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
        let text = render(&program, &[], &SourceIndex::single("bench.axle", SOURCE));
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
