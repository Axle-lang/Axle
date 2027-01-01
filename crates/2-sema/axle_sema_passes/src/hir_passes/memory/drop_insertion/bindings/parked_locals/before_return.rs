//! The parked names a `return` can still hand back.
//!
//! ```text
//!    if (n == 0) { eat(own c); return other; }      c parked, `other` returned
//!    return c;                                      no path comes here from there
//! ```
//!
//! Entry: a body and the names it parks anywhere. Exit: the names parked at a point
//! from which control can reach a `return` that hands them out, or `None` when the
//! flow graph does not show every path of the body.

use std::collections::HashSet;
use std::ptr;

use axle_hir_core::ids::LocalId;

use axle_hir::expr::{Binding, CaptureSource, HirExpr, HirExprKind};
use axle_hir::query::Probe;
use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};
use axle_hir::visitor::{walk_hir_block, walk_hir_expr, walk_hir_stmt, HirVisit};

use axle_sema_facts::cfg::descent::{descend, Descend, HandlerWiring, Part};
use axle_sema_ownership::reach::Reach;

use super::renames::Renames;
use super::scan::{ArgumentFacts, Scan};

/// The names of `scan` parked before a `return` that can hand them back.
pub(super) fn parked_before_a_return(
    body: &HirBlock,
    arguments: ArgumentFacts<'_>,
    scan: &Scan<'_>,
) -> Option<HashSet<Binding>> {
    if scan.parked.is_empty() {
        return Some(HashSet::new());
    }
    let mut reader = PointReader {
        arguments,
        jumps: Jumps::InTheGraph,
    };
    let cfg = descend(body, &mut reader)?;
    if reader.jumps == Jumps::HiddenInAValue {
        return None;
    }

    let held = Contents::names_held_in(body, arguments, &scan.renames);
    let mut kept = HashSet::new();
    for (node, point) in cfg.nodes().iter().enumerate() {
        let handed_back = held.closure_of(point.hands_back.iter().copied());
        if handed_back.is_disjoint(&scan.parked) {
            continue;
        }
        for earlier in cfg.reaching(node) {
            kept.extend(cfg.nodes()[earlier].parks.intersection(&handed_back));
        }
    }
    Some(kept)
}

/// What one point of a body does with its names.
struct Point {
    parks: HashSet<Binding>,
    /// The names the value returned here may be made of. The tail of a block counts as one,
    /// though only the body's own leaves the function: a name too many keeps it parked.
    hands_back: HashSet<Binding>,
}

/// Whether the graph shows every jump of the body.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Jumps {
    InTheGraph,
    /// A `break` or a `return` in the arm of a `match` some expression reads: the
    /// node goes on to the next one, and the edge to where the jump leads is missing.
    HiddenInAValue,
}

struct PointReader<'a> {
    arguments: ArgumentFacts<'a>,
    jumps: Jumps,
}

impl Descend for PointReader<'_> {
    type Node = Point;

    const HANDLERS: HandlerWiring = HandlerWiring::FromEveryRaise;

    fn node(&mut self, part: Part<'_>) -> Point {
        if hides_a_jump(part) {
            self.jumps = Jumps::HiddenInAValue;
        }
        Point {
            parks: Scan::parked_by(part, self.arguments),
            hands_back: returned_value(part)
                .map(|value| NamesWithin::of(value, self.arguments))
                .unwrap_or_default(),
        }
    }
}

fn returned_value(part: Part<'_>) -> Option<&HirExpr> {
    match part {
        Part::Tail(value) => Some(value),
        Part::Stmt(stmt) => match &stmt.kind {
            HirStmtKind::Return(value) => value.as_ref(),
            _ => None,
        },
        Part::Expr(_) | Part::Pattern(_) | Part::Synthetic => None,
    }
}

fn hides_a_jump(part: Part<'_>) -> bool {
    let is_a_jump = |stmt: &HirStmt| {
        matches!(
            stmt.kind,
            HirStmtKind::Return(_)
                | HirStmtKind::Throw(_)
                | HirStmtKind::Break
                | HirStmtKind::Continue
        )
    };
    match part {
        Part::Stmt(whole) => {
            whole.any_stmt(|stmt| Probe::found_when(!ptr::eq(stmt, whole) && is_a_jump(stmt)))
        }
        Part::Expr(value) | Part::Tail(value) => {
            value.any_stmt(|stmt| Probe::found_when(is_a_jump(stmt)))
        }
        Part::Pattern(_) | Part::Synthetic => false,
    }
}

/// The names a value may be made of: those it reads, except what it only gives to a call.
/// `same(own c)` is the object `same` answers with, whatever became of `c`.
struct NamesWithin<'a> {
    arguments: ArgumentFacts<'a>,
    names: HashSet<Binding>,
}

impl<'a> NamesWithin<'a> {
    fn of(value: &HirExpr, arguments: ArgumentFacts<'a>) -> HashSet<Binding> {
        let mut within = Self {
            arguments,
            names: HashSet::new(),
        };
        within.visit_expr(value);
        within.names
    }
}

impl HirVisit for NamesWithin<'_> {
    fn visit_expr(&mut self, expr: &HirExpr) {
        self.names.extend(Binding::named_by(expr));
        let HirExprKind::Call(call) = &expr.kind else {
            return walk_hir_expr(self, expr);
        };
        for (position, argument) in call.args.iter().enumerate() {
            if !self.arguments.takes_for_good(&call.target, position) {
                self.visit_expr(argument);
            }
        }
    }

    fn visit_capture_source(&mut self, source: &CaptureSource) {
        self.names.extend(Binding::captured_from(source));
    }
}

/// What each name may hold, as the names within the values it was filled with:
/// `let pack = Pack { card: c }; return pack;` hands `c` back.
struct Contents<'a> {
    arguments: ArgumentFacts<'a>,
    names_in: Reach<Binding>,
}

impl<'a> Contents<'a> {
    /// From each name of `body` to the ones it may hold, its other names included.
    fn names_held_in(
        body: &HirBlock,
        arguments: ArgumentFacts<'a>,
        renames: &Renames,
    ) -> Reach<Binding> {
        let mut contents = Self {
            arguments,
            names_in: renames.names_of_each_block(),
        };
        walk_hir_block(&mut contents, body);
        contents.names_in
    }

    fn add_value(&mut self, holder: LocalId, value: &HirExpr) {
        let within = NamesWithin::of(value, self.arguments);
        self.names_in.record(Binding::Local(holder), within);
    }
}

impl HirVisit for Contents<'_> {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if let HirStmtKind::VariableDecl(decl) = &stmt.kind {
            if let Some(init) = &decl.init {
                self.add_value(decl.local, init);
            }
        }
        walk_hir_stmt(self, stmt);
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        if let Some((local, value)) = expr.stored_into_local() {
            self.add_value(local, value);
        }
        walk_hir_expr(self, expr);
    }
}
