//! Layer: L4 — Handlers.
//!
//! Binding-aware read/write tracking — the "spy" view. Given a function
//! and a binding name, it walks the analysed HIR and returns every site
//! that reads or writes that binding, with a role and a source line/col.
//! Exact where a textual `grep:` is not: it keys on the resolved binding
//! id (`LocalId` / `ParamId` / `GlobalId`), so it never confuses `x` with
//! `xs` / `max` / `index`.
//!
//! Reads surface as `HirExprKind::Local/Param/Global`; writes as an
//! `Assign` whose `HirLValue` target is the binding; `Compound` / `IncDec`
//! are read-writes. There is no `HirLValue::Global`, so a global is
//! read-only by construction — its spy yields read sites across the whole
//! program (a local / param is scoped to its one function).
//!
//! Entry: `render(unit, fn_name, binding, budget)`.

use serde_json::{json, Value};

use axle_hir_core::ids::{GlobalId, LocalId, ParamId};

use axle_hir::expr::{HirExpr, HirExprKind, HirLValue};
use axle_hir::pretty::pretty_stored_type;
use axle_hir::program::{HirFunction, HirProgram};
use axle_hir::visitor::{walk_hir_expr, HirVisit};

use crate::compile::diag::line_col;
use crate::compile::Unit;
use crate::envelope::{Envelope, Verdict};
use crate::error_model::ErrorInfo;
use crate::introspect::Budget;

/// Which binding the spy tracks. A local / param is function-scoped; a
/// global is program-wide (and never written).
#[derive(Clone, Copy, PartialEq, Eq)]
enum Target {
    Local(LocalId),
    Param(ParamId),
    Global(GlobalId),
}

/// How a site touches the binding.
#[derive(Clone, Copy)]
enum Role {
    Read,
    Write,
    ReadWrite,
}

impl Role {
    fn tag(self) -> &'static str {
        match self {
            Role::Read => "read",
            Role::Write => "write",
            Role::ReadWrite => "read-write",
        }
    }
}

/// The `HirVisit` walker collecting every access to `target`. `reads` /
/// `writes` are full totals (a read-write counts in both); `accesses` is
/// capped at `max` with `truncated` flagged past it.
struct AccessSpy<'a> {
    target: Target,
    source: &'a str,
    accesses: Vec<Value>,
    reads: usize,
    writes: usize,
    max: usize,
    truncated: bool,
}

impl AccessSpy<'_> {
    /// `true` when an lvalue write targets the tracked local / param
    /// directly (a global has no writable lvalue; field / index / deref
    /// targets a different place).
    fn lvalue_hits(&self, lv: &HirLValue) -> bool {
        match (self.target, lv) {
            (Target::Local(t), HirLValue::Local(id)) => t == *id,
            (Target::Param(t), HirLValue::Param(id)) => t == *id,
            _ => false,
        }
    }

    /// `true` when a leaf read expression names the tracked binding.
    fn read_hits(&self, kind: &HirExprKind) -> bool {
        match (self.target, kind) {
            (Target::Local(t), HirExprKind::Local(id)) => t == *id,
            (Target::Param(t), HirExprKind::Param(id)) => t == *id,
            (Target::Global(t), HirExprKind::Global(id)) => t == *id,
            _ => false,
        }
    }

    /// Tally a site and, within budget, append its `{node_id, role, line,
    /// col}` row.
    fn record(&mut self, expr: &HirExpr, role: Role) {
        match role {
            Role::Read => self.reads += 1,
            Role::Write => self.writes += 1,
            Role::ReadWrite => {
                self.reads += 1;
                self.writes += 1;
            }
        }
        if self.accesses.len() < self.max {
            let (line, col) = line_col(self.source, expr.span.start() as usize);
            self.accesses.push(json!({
                "node_id": expr.id.0,
                "role": role.tag(),
                "line": line,
                "col": col,
            }));
        } else {
            self.truncated = true;
        }
    }
}

impl AccessSpy<'_> {
    /// How this node touches the tracked binding, if at all. Writes are
    /// checked first (an `Assign` / `Compound` / `IncDec` whose lvalue is the
    /// binding); a bare `Local`/`Param`/`Global` read is last. `if let`
    /// rather than a `match` wildcard so a new `HirExprKind` can't be
    /// silently swept into "no touch".
    fn classify(&self, kind: &HirExprKind) -> Option<Role> {
        if let HirExprKind::Assign(a) = kind {
            if self.lvalue_hits(&a.target) {
                return Some(Role::Write);
            }
        }
        if let HirExprKind::Compound(c) = kind {
            if self.lvalue_hits(&c.target) {
                return Some(Role::ReadWrite);
            }
        }
        if let HirExprKind::IncDec(d) = kind {
            if self.lvalue_hits(&d.target) {
                return Some(Role::ReadWrite);
            }
        }
        if self.read_hits(kind) {
            return Some(Role::Read);
        }
        None
    }
}

impl HirVisit for AccessSpy<'_> {
    fn visit_expr(&mut self, expr: &HirExpr) {
        if let Some(role) = self.classify(&expr.kind) {
            self.record(expr, role);
        }
        // Descend regardless: the value side of an assign, and any nested
        // read (e.g. `x` in `arr[x] = x + 1`), must still be visited.
        walk_hir_expr(self, expr);
    }
}

/// The resolved binding to spy on, plus the display facts for the report.
struct Resolved<'a> {
    target: Target,
    kind: &'static str,
    ty: String,
    scope: Scope<'a>,
}

/// Where the binding's accesses live: one function (local / param) or the
/// whole program (global).
enum Scope<'a> {
    Function(&'a HirFunction),
    Program,
}

/// Resolve `binding` within `func`: a local, then a param, else a
/// program-wide global. `None` when nothing matches.
fn resolve<'a>(hir: &'a HirProgram, func: &'a HirFunction, binding: &str) -> Option<Resolved<'a>> {
    if let Some(l) = func.locals.iter().find(|l| l.name == binding) {
        return Some(Resolved {
            target: Target::Local(l.id),
            kind: "local",
            ty: pretty_stored_type(&hir.types, &l.ty),
            scope: Scope::Function(func),
        });
    }
    if let Some(p) = func.params.iter().find(|p| p.name == binding) {
        return Some(Resolved {
            target: Target::Param(p.id),
            kind: "param",
            ty: pretty_stored_type(&hir.types, &p.ty),
            scope: Scope::Function(func),
        });
    }
    let g = hir.globals.iter().find(|g| g.name == binding)?;
    Some(Resolved {
        target: Target::Global(g.id),
        kind: "global",
        ty: pretty_stored_type(&hir.types, &g.ty),
        scope: Scope::Program,
    })
}

/// Track every read / write of `binding` inside `fn_name`. A local / param
/// is searched in that function; a global is searched program-wide.
pub fn render(unit: &Unit, fn_name: &str, binding: &str, budget: &Budget) -> Envelope {
    let hir = &unit.hir;
    let Some(func) = hir.functions.iter().find(|f| f.name == fn_name) else {
        return Envelope::new(Verdict::Empty, format!("no function `{fn_name}`"));
    };
    let Some(resolved) = resolve(hir, func, binding) else {
        return Envelope::new(
            Verdict::Empty,
            format!("no binding `{binding}` in `{fn_name}`"),
        )
        .with_error(ErrorInfo::tool(
            "E_NO_BINDING",
            format!("`{binding}` is not a local, param, or global"),
        ));
    };

    let mut spy = AccessSpy {
        target: resolved.target,
        source: &unit.source,
        accesses: Vec::new(),
        reads: 0,
        writes: 0,
        max: budget.grep_max,
        truncated: false,
    };
    match resolved.scope {
        Scope::Function(f) => spy.visit_function(f),
        Scope::Program => spy.visit_program(hir),
    }

    let summary = format!(
        "`{binding}`: {} read(s), {} write(s)",
        spy.reads, spy.writes
    );
    Envelope::pass(summary)
        .with_data(json!({
            "binding": {
                "name": binding,
                "kind": resolved.kind,
                "ty": resolved.ty,
                "mutable": spy.writes > 0,
            },
            "reads": spy.reads,
            "writes": spy.writes,
            "accesses": spy.accesses,
        }))
        .truncated(spy.truncated)
}
