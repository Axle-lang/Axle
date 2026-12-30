//! Layer: L4 — Handlers.
//!
//! Ownership, per **binding** rather than per function.
//!
//! [`facts`](super::facts) answers what a *function* does, [`why`](super::why)
//! what a *decision* concluded, [`trace`](super::trace) what a *pass* ran. None
//! of them answers the question an author actually asks when memory goes wrong:
//! *what happened to this variable* — who else names its storage, who was
//! handed it, and where (if anywhere) it is released.
//!
//! [`spy`](super::spy) is the neighbouring view and the division is
//! deliberate: it answers *where* a binding is touched, site by site with a
//! line and column. This one answers *who owns it and where it dies*. Read
//! counts are therefore not repeated here — one fact, one place.
//!
//! That question was answerable only by instrumenting `drop_insertion` by hand
//! and reading the printout, which is how the gap was found. Everything below is
//! read off the analysed HIR: the release statements the pass inserted are
//! nodes in the body, and so is every read, alias and hand-off. Nothing here
//! re-derives a decision — it reports the ones already taken. Why a release was
//! not taken comes from the decision journal of the same compilation.
//!
//! # What "never released" means, and does not
//!
//! An owned binding with no release is a **leak**, and the compiler's
//! conservative default produces them deliberately: `returns_fresh` classifies
//! anything it cannot prove as not-owned so the binding is left un-freed rather
//! than freed twice. So a name in the `unreleased` list is not automatically a
//! bug — it is the list of places where the compiler declined to prove
//! ownership, which is exactly the list worth reading.
//!
//! The converse is not reported because it cannot happen: the kernel's
//! `ReleaseLedger` files at most one release per backing and refuses a second,
//! so this view can show a missing release and never a duplicated one.
//!
//! Entry: `render(unit, log, filter)`.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{json, Value};

use axle_hir_core::ids::{FunctionId, HirNodeId, LocalId};
use axle_hir_core::verdict::HirAllocStrategy;

use axle_hir::expr::{HirExpr, HirExprKind, HirLValue};
use axle_hir::pretty::pretty_stored_type;
use axle_hir::program::{HirFunction, HirLocal, HirProgram};
use axle_hir::stmt::{HirStmt, HirStmtKind};
use axle_hir::visitor;
use axle_hir::visitor::{walk_hir_expr, walk_hir_stmt, HirVisit};

use axle_sema_decisions::{Blocker, Decision, Outcome, Subject};

use crate::compile::Unit;
use crate::envelope::{Envelope, Verdict};

/// What the caller asked to see.
pub struct Filter<'a> {
    /// Restrict to one function by name.
    pub function: Option<&'a str>,
    /// Restrict to bindings whose name contains this.
    pub local: Option<&'a str>,
    /// Report only bindings that own storage and carry no release.
    pub unreleased_only: bool,
}

/// One release observed on a binding, named by the statement kind that
/// performs it.
///
/// A flat tag rather than a typed enum per release shape: the consumer is an
/// agent reading JSON, and a stable string it can filter on is worth more than
/// a structure it has to match. The tag is the `HirStmtKind` name, so it reads
/// the same in this view and in the HIR dump beside it.
#[derive(Clone)]
struct Release {
    tag: &'static str,
}

/// Everything observed about one binding in one function body.
#[derive(Default)]
struct Life {
    /// Names whose declaration reads this binding — `let b = a;`.
    aliased_by: BTreeSet<LocalId>,
    /// Bindings this one was initialised from.
    aliases: BTreeSet<LocalId>,
    /// Call / constructor sites this binding was handed to.
    handed_to: Vec<String>,
    /// Release statements targeting it, with the statement kind.
    released_by: Vec<Release>,
    /// Initialised from a `StackAlloc`, or from an array allocation routed to a
    /// frame slot: the storage lives in the frame, so the binding's type names
    /// no heap storage to release.
    frame_backed: bool,
    /// The nodes a release verdict about this binding is filed on: what it is
    /// declared with and each store into it.
    nodes: Vec<HirNodeId>,
    /// The functions whose result it was declared with: what one of them says
    /// of its inputs decides whether this binding may be released.
    made_by: Vec<FunctionId>,
}

/// Whether a binding owns storage a release would have to reclaim.
///
/// [`HirType::names_heap_storage`] answers for the binding's type; the walk
/// adds the one fact only the body holds — an object the escape analysis placed
/// on the stack (`StackAlloc`), or an array buffer routed to a frame slot, is
/// the frame's, whatever its type says. Listing frame storage as unreleased
/// would be crying wolf. A binding this answers `true` for with no release
/// is what the `unreleased` list is made of.
fn owns_storage(l: &HirLocal, life: &Life) -> bool {
    !life.frame_backed && l.ty.names_heap_storage()
}

/// The binding an expression ultimately names, peeling the shapes that do not
/// change *which storage* is meant.
///
/// A cast and a parenthesised read address the same bytes as what they wrap, so
/// a release aimed at `(x as ptr)` is a release of `x`. Anything else answers
/// `None` — a field or an index names storage *inside* another binding, and
/// collapsing it onto the parent would report a release the parent never got.
fn names_local(e: &HirExpr) -> Option<LocalId> {
    if let HirExprKind::Local(id) = &e.kind {
        return Some(*id);
    }
    if let HirExprKind::Cast(c) = &e.kind {
        return names_local(&c.expr);
    }
    None
}

/// Walks one function body and records what happened to each binding.
struct LifeWalk<'a> {
    program: &'a HirProgram,
    lives: BTreeMap<LocalId, Life>,
}

impl LifeWalk<'_> {
    fn life(&mut self, id: LocalId) -> &mut Life {
        self.lives.entry(id).or_default()
    }

    /// Record every binding an argument list hands to a callee.
    fn note_handoff(&mut self, args: &[HirExpr], site: &str) {
        for a in args {
            if let Some(id) = names_local(a) {
                self.life(id).handed_to.push(site.to_string());
            }
        }
    }
}

impl HirVisit for LifeWalk<'_> {
    // The wildcard makes this a *view* rather than a second copy of the
    // statement taxonomy: the arms below name the release kinds and the
    // declaration, every other statement is walked without comment. The cost
    // is real — a release kind added to `HirStmtKind` will not appear here and
    // nothing goes red. The readers that must not miss one are the walkers in
    // `axle_hir::visitor` and the codegen dispatchers.
    #[allow(clippy::wildcard_enum_match_arm)]
    fn visit_stmt(&mut self, s: &HirStmt) {
        match &s.kind {
            // A declaration initialised from another binding is the alias edge
            // the ledger collapses; recorded from both ends so either name
            // answers the question.
            HirStmtKind::VariableDecl(d) => {
                if let Some(init) = &d.init {
                    self.life(d.local).nodes.push(init.peel_casts().id);
                    let maker = init
                        .produced_by_call()
                        .and_then(|made| self.program.resolve_call_fid(&made.call.target));
                    self.life(d.local).made_by.extend(maker);
                    if let Some(src) = names_local(init) {
                        self.life(d.local).aliases.insert(src);
                        self.life(src).aliased_by.insert(d.local);
                    }
                    let frame_slot =
                        init.kind.array_strategy() == Some(HirAllocStrategy::StackAlloca);
                    if matches!(init.kind, HirExprKind::StackAlloc(_)) || frame_slot {
                        self.life(d.local).frame_backed = true;
                    }
                }
            }
            HirStmtKind::FreeArray { ptr, .. } => self.note_release(ptr, "FreeArray"),
            HirStmtKind::DropArray { ptr, .. } => self.note_release(ptr, "DropArray"),
            HirStmtKind::DropOwnedObject { ptr, .. } => self.note_release(ptr, "DropOwnedObject"),
            HirStmtKind::DropTraitObject { ptr, .. } => self.note_release(ptr, "DropTraitObject"),
            HirStmtKind::StringFree(e) => self.note_release(e, "StringFree"),
            // Addressed by its storage rather than an expression: the payload
            // teardown is aimed at the binding itself, not at a value read
            // out of it.
            HirStmtKind::DropEnumPayload { storage, .. } => {
                if let Some(local) = storage.local() {
                    self.life(local).released_by.push(Release {
                        tag: "DropEnumPayload",
                    });
                }
            }
            HirStmtKind::CloseStdlibHandle { handle, .. } => {
                self.note_release(handle, "CloseStdlibHandle")
            }
            HirStmtKind::CancelFutureHandle { handle } => {
                self.note_release(handle, "CancelFutureHandle")
            }
            HirStmtKind::StackDtor { ptr, .. } => self.note_release(ptr, "StackDtor"),
            HirStmtKind::Free(e) => self.note_release(e, "Free (written by hand)"),
            _ => {}
        }
        walk_hir_stmt(self, s);
    }

    #[allow(clippy::wildcard_enum_match_arm)]
    fn visit_expr(&mut self, e: &HirExpr) {
        match &e.kind {
            HirExprKind::Assign(assign) => {
                if let HirLValue::Local(target) = &assign.target {
                    self.life(*target).nodes.push(e.id);
                }
            }
            HirExprKind::Call(c) => self.note_handoff(&c.args, &c.target.describe()),
            HirExprKind::HeapAlloc(a)
            | HirExprKind::StackAlloc(a)
            | HirExprKind::SharedAlloc(a) => self.note_handoff(&a.args, "new"),
            _ => {}
        }
        walk_hir_expr(self, e);
    }
}

impl LifeWalk<'_> {
    fn note_release(&mut self, target: &HirExpr, tag: &'static str) {
        if let Some(id) = names_local(target) {
            self.life(id).released_by.push(Release { tag });
        }
    }
}

/// The tag a binding released off its stamp rather than by a statement
/// carries, so the two are told apart in the report.
const STAMPED_STRING_FREE: &str = "owns_ffi_string (scope-exit string free)";

/// The tag of the other stamped release: the frame reclaims the whole owned
/// graph at scope exit, so `drop_insertion` emits no `DropOwnedObject` for
/// the binding by design.
const STAMPED_FRAME_RECLAIM: &str = "frame_reclaims_owned_graph (frame-exit reclaim)";

/// Every release a binding gets, statements **and** stamps.
///
/// Not every release is a statement, and reading only the body is how this
/// view first answered "never released" for a string the compiler frees on
/// every path. An FFI-owned `string` carries its release as
/// [`HirLocal::owns_ffi_string`] and `emit_body` emits `axle_string_free` from
/// that field — the same split CONV-004 names, where the fact lives on the
/// local and codegen reads it rather than mirroring it.
///
/// A leak list that cried wolf on every owned string would be read once and
/// then ignored, so the stamp counts.
fn releases_of(l: &HirLocal, life: &Life) -> Vec<&'static str> {
    let mut out: Vec<&'static str> = life.released_by.iter().map(|e| e.tag).collect();
    if l.owns_ffi_string {
        out.push(STAMPED_STRING_FREE);
    }
    if l.frame_reclaims_owned_graph {
        out.push(STAMPED_FRAME_RECLAIM);
    }
    out
}

/// The sharing verdict of the class a binding of type `ty` points at, or `null`
/// for a binding that points at no class.
///
/// `counted` says the class's instances may have several holders, so the
/// binding is one of them rather than the sole owner.
fn sharing_of(unit: &Unit, ty: &axle_hir_core::ty::HirType) -> Value {
    ty.peel_class_id()
        .and_then(|id| unit.hir.type_def(id).class_facts())
        .map_or(Value::Null, |facts| json!(facts.sharing.label()))
}

/// One refusal of the journal, as the report spells it; `None` for a line that
/// refuses nothing.
fn refusal(d: &Decision) -> Option<Value> {
    match d.outcome {
        Outcome::Declined(blocker) => Some(json!({
            "why": format!("{blocker:?}"),
            "unblock": blocker.what_would_unblock(),
            "detail": d.detail,
        })),
        Outcome::Applied(_) | Outcome::PassChangedProgram => None,
    }
}

/// The values `f` computes and never releases because no name holds them. They
/// belong to no binding, so the per-binding list cannot show them.
fn unnamed_in(log: &[Decision], f: &HirFunction) -> Vec<Value> {
    log.iter()
        .filter(|d| d.function == Some(f.id))
        .filter(|d| d.outcome == Outcome::Declined(Blocker::TemporaryHasNoName))
        .filter_map(refusal)
        .collect()
}

/// The refusals the journal filed about one binding of `f`: the lines on a node
/// its value goes through, the lines of `f` that name it, and what the function
/// it came from could not say of its inputs.
fn refusals_of(log: &[Decision], f: &HirFunction, l: &HirLocal, life: &Life) -> Vec<Value> {
    log.iter()
        .filter(|d| {
            let its_maker = d.function.is_some_and(|made| life.made_by.contains(&made));
            if d.subject == Subject::InputFlow {
                return its_maker;
            }
            if d.subject != Subject::NameRelease {
                return false;
            }
            // A synthesised node shares one id, which places nothing.
            let on_its_node = d
                .node
                .is_some_and(|node| node != HirNodeId::SYNTHETIC && life.nodes.contains(&node));
            let names_it = d.function == Some(f.id) && d.is_about_name(&l.name);
            on_its_node || names_it
        })
        .filter_map(refusal)
        .collect()
}

/// The report for one binding of `f`.
fn local_report(
    unit: &Unit,
    log: &[Decision],
    f: &HirFunction,
    l: &HirLocal,
    life: Option<&Life>,
) -> Value {
    let types = &unit.hir.types;
    let empty = Life::default();
    let life = life.unwrap_or(&empty);
    let releases = releases_of(l, life);
    let why_not_released = match releases.is_empty() && owns_storage(l, life) {
        true => refusals_of(log, f, l, life),
        false => Vec::new(),
    };
    json!({
        "name": l.name,
        "id": l.id,
        "type": pretty_stored_type(types, &l.ty),
        "owns_storage": owns_storage(l, life),
        "slot_class": format!("{:?}", l.slot_class),
        "sharing": sharing_of(unit, &l.ty),
        "owns_ffi_string": l.owns_ffi_string,
        "aliases": life.aliases.iter().copied().collect::<Vec<_>>(),
        "aliased_by": life.aliased_by.iter().copied().collect::<Vec<_>>(),
        "handed_to": life.handed_to,
        "released_by": releases,
        "released": !releases.is_empty(),
        "why_not_released": why_not_released,
    })
}

/// Walk one function and report the bindings that pass `filter`.
fn function_report(
    unit: &Unit,
    log: &[Decision],
    f: &HirFunction,
    filter: &Filter<'_>,
) -> Option<Value> {
    let mut w = LifeWalk {
        program: &unit.hir,
        lives: BTreeMap::new(),
    };
    visitor::walk_hir_block(&mut w, &f.body);

    let locals: Vec<Value> = f
        .locals
        .iter()
        .filter(|l| filter.local.is_none_or(|n| l.name.contains(n)))
        .filter(|l| {
            if !filter.unreleased_only {
                return true;
            }
            let empty = Life::default();
            let life = w.lives.get(&l.id).unwrap_or(&empty);
            owns_storage(l, life) && releases_of(l, life).is_empty()
        })
        .map(|l| local_report(unit, log, f, l, w.lives.get(&l.id)))
        .collect();

    // A value with no name matches no name asked for.
    let unnamed = match filter.local {
        Some(_) => Vec::new(),
        None => unnamed_in(log, f),
    };
    if locals.is_empty() && unnamed.is_empty() {
        return None;
    }
    Some(json!({ "function": f.name, "locals": locals, "unnamed": unnamed }))
}

/// Emit the ownership view for the whole program, or the slice `filter` names.
pub fn render(unit: &Unit, log: &[Decision], filter: &Filter<'_>) -> Envelope {
    let functions: Vec<Value> = unit
        .hir
        .functions
        .iter()
        .filter(|f| filter.function.is_none_or(|n| f.name == n))
        .filter_map(|f| function_report(unit, log, f, filter))
        .collect();

    if functions.is_empty() {
        let what = match (filter.function, filter.local, filter.unreleased_only) {
            (_, _, true) => "no owned value is left unreleased".to_string(),
            (Some(f), None, _) => format!("no bindings in `{f}`"),
            (_, Some(l), _) => format!("no binding matching `{l}`"),
            _ => "no bindings".to_string(),
        };
        return Envelope::new(Verdict::Empty, what);
    }
    let count = |list: &str| -> usize {
        functions
            .iter()
            .filter_map(|f| f.get(list).and_then(Value::as_array).map(Vec::len))
            .sum()
    };
    let (total, unnamed) = (count("locals"), count("unnamed"));
    let headline = if filter.unreleased_only {
        format!(
            "{total} owning binding(s) with no release and {unnamed} value(s) no name holds, across {} function(s)",
            functions.len()
        )
    } else {
        format!("{total} binding(s) across {} function(s)", functions.len())
    };
    Envelope::pass(headline).with_data(json!({ "functions": functions }))
}
