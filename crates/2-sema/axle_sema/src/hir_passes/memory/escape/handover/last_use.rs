//! Which named arguments of a launch are the frame's last use of what they
//! name — the ones the frame can hand to the task.
//!
//! A frame that keeps reading a value after launching a task with it cannot
//! give it away: its own release, at scope exit, is the only one ordered after
//! its reads. A frame that never names the value again has nothing left to
//! order, and handing the release to the task is what lets the task outlive
//! the frame. So the question is positional, and it is asked of one block:
//!
//! - the launch is the whole of statement `k` — a `let`, an expression
//!   statement, a `return`, a store — of the block that declared the local, so
//!   it runs exactly once per declaration;
//! - statement `k` names the local once, as this argument;
//! - nothing after `k` in the block names it;
//! - between the declaration and `k`, every appearance only borrows it for the
//!   length of an expression: a projection, an element store, an argument a
//!   callee does not keep. A copy into another name, an earlier launch, a
//!   `defer`, a closure — anything whose effect outlives its statement — keeps
//!   it with the frame.
//!
//! Conservative towards leaking: every refusal leaves the release with the
//! frame, as before the launch existed. A path that leaves the block between
//! the declaration and the launch (an early `return`) releases nothing, since
//! the frame's release is withheld for the whole function — a leak on that
//! path, never a second release.
//!
//! An `own` parameter is asked a coarser question, because it is declared at
//! the function's entry and any statement of any block may name it: it is
//! handed over only when its one appearance in the whole body is this launch,
//! and the launch is not in a loop. The frame withholds an `own` parameter
//! handed to any launch whatever the answer, so a refusal here leaks, and an
//! acceptance makes the worker its one releaser.
//!
//! A launch argument that reads a field of such a local (`spawn work(j.ds)`)
//! names storage the local owns, so the same positional rules decide whether the
//! task takes the whole object ([`Handed::rooted`]). It is asked only of a local
//! bound to an allocation that escaped: the frame files no release for it, so
//! the task becomes the one releaser and no second release can exist.
//!
//! Entry: the body as lowered, before `drop_insertion`. Exit: argument
//! positions only.

use std::collections::{HashMap, HashSet};

use axle_hir::{
    ArgHandover, CaptureSource, HandedRelease, HirBlock, HirExpr, HirExprKind, HirLValue, HirSpawn,
    HirStmt, HirStmtKind, HirType, LocalId, ParamId,
};

use super::appearances::{last_use_at, sole_appearance_at};
use super::fate::FateTables;

/// What one function contributes to the question.
pub(super) struct FunctionFacts<'a> {
    pub(super) tables: &'a FateTables<'a>,
    /// Each local's declared type.
    pub(super) local_tys: HashMap<LocalId, HirType>,
    /// The locals declared from storage this frame obtained and never rebound.
    pub(super) obtained: HashSet<LocalId>,
    /// The locals bound to a bare heap allocation whose release belongs to
    /// whoever it escaped to, never rebound: `drop_insertion` files no
    /// scope-exit release for these, so a worker that takes one is its only
    /// releaser.
    pub(super) escaped_allocs: HashSet<LocalId>,
    /// The `own` parameters whose only appearance in the body is a launch
    /// argument, with their declared types: the frame owns each from its entry
    /// and nothing else in the body can read it, write it or capture it.
    pub(super) owned_params: HashMap<ParamId, HirType>,
}

/// What a launch argument names: a local, or an `own` parameter.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Binding {
    Local(LocalId),
    Param(ParamId),
}

impl Binding {
    /// The binding `expr` reads, when it reads one.
    pub(super) fn read_by(expr: &HirExpr) -> Option<Self> {
        match expr.kind {
            HirExprKind::Local(local) => Some(Self::Local(local)),
            HirExprKind::Param(param) => Some(Self::Param(param)),
            _ => None,
        }
    }

    pub(super) fn is_read_by(self, expr: &HirExpr) -> bool {
        Self::read_by(expr) == Some(self)
    }

    pub(super) fn is_written_by(self, lvalue: &HirLValue) -> bool {
        match (self, lvalue) {
            (Self::Local(local), HirLValue::Local(written)) => local == *written,
            (Self::Param(param), HirLValue::Param(written)) => param == *written,
            (Self::Local(_) | Self::Param(_), _) => false,
        }
    }

    pub(super) fn is_captured_from(self, source: &CaptureSource) -> bool {
        match (self, source) {
            (Self::Local(local), CaptureSource::Local(captured)) => local == *captured,
            (Self::Param(param), CaptureSource::Param(captured)) => param == *captured,
            (Self::Local(_) | Self::Param(_), _) => false,
        }
    }
}

/// Whether the block a launch sits in runs at most once per call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum BlockScope {
    /// No enclosing loop: the launch runs once, or not at all.
    Once,
    /// Inside a loop or a deferred statement: the launch may run again.
    Repeating,
}

impl BlockScope {
    /// The scope of the blocks nested in `stmt`, itself in `self`.
    pub(super) fn within(self, stmt: &HirStmt) -> Self {
        match (self, &stmt.kind) {
            (Self::Repeating, _) => Self::Repeating,
            (
                Self::Once,
                HirStmtKind::While(_)
                | HirStmtKind::DoWhile(_)
                | HirStmtKind::ForLoop(_)
                | HirStmtKind::ForOf(_)
                | HirStmtKind::Defer(_),
            ) => Self::Repeating,
            (Self::Once, _) => Self::Once,
        }
    }
}

/// The launch statement `stmt` is wholly made of, when it is one.
pub(super) fn top_launch(stmt: &HirStmt) -> Option<&HirSpawn> {
    let expr = match &stmt.kind {
        HirStmtKind::VariableDecl(decl) => decl.init.as_ref()?,
        HirStmtKind::Expression(e) => match &e.kind {
            HirExprKind::Assign(a) => a.value.as_ref(),
            _ => e,
        },
        HirStmtKind::Return(Some(e)) => e,
        _ => return None,
    };
    match &expr.peel_casts().kind {
        HirExprKind::Spawn(spawn) => Some(spawn),
        _ => None,
    }
}

/// [`top_launch`], for the stamping walk.
pub(super) fn top_launch_mut(stmt: &mut HirStmt) -> Option<&mut HirSpawn> {
    // An assignment is peeled only as the statement itself, as `top_launch` does.
    let mut assign_peelable = matches!(stmt.kind, HirStmtKind::Expression(_));
    let mut expr = match &mut stmt.kind {
        HirStmtKind::VariableDecl(decl) => decl.init.as_mut()?,
        HirStmtKind::Expression(e) => e,
        HirStmtKind::Return(Some(e)) => e,
        _ => return None,
    };
    loop {
        expr = match &mut expr.kind {
            HirExprKind::Assign(a) if assign_peelable => {
                assign_peelable = false;
                a.value.as_mut()
            }
            HirExprKind::Cast(c) => {
                assign_peelable = false;
                c.expr.as_mut()
            }
            HirExprKind::Spawn(spawn) => return Some(spawn),
            _ => return None,
        };
    }
}

/// What the frame gives the task at one launch statement.
#[derive(Debug, Default)]
pub(super) struct Handed {
    /// The argument positions that name a local the task takes over.
    pub(super) named: Vec<usize>,
    /// The argument positions that read a field of an object the task takes
    /// over, with the release that object is owed.
    pub(super) rooted: Vec<RootedArgument>,
}

/// An argument reading a field of an object the task takes over whole.
#[derive(Debug)]
pub(super) struct RootedArgument {
    /// The argument's position.
    pub(super) index: usize,
    /// The local the chain of field reads starts from.
    pub(super) root: LocalId,
    /// The release that object is owed.
    pub(super) release: HandedRelease,
}

impl Handed {
    /// `true` when the launch hands the task nothing beyond its baseline.
    pub(super) fn is_empty(&self) -> bool {
        self.named.is_empty() && self.rooted.is_empty()
    }
}

/// What the launch at `block.stmts[k]` hands to the task, per the rules in the
/// module header.
pub(super) fn handed_at(
    block: &HirBlock,
    k: usize,
    scope: BlockScope,
    cx: &FunctionFacts<'_>,
) -> Handed {
    let Some(stmt) = block.stmts.get(k) else {
        return Handed::default();
    };
    let Some(spawn) = top_launch(stmt) else {
        return Handed::default();
    };
    let named = spawn
        .launch_args()
        .iter()
        .enumerate()
        .filter_map(|(index, arg)| Some((index, Binding::read_by(arg)?)))
        .filter(|&(index, binding)| {
            handable(cx, spawn, index, binding)
                && last_use_at(block, k, binding, scope, cx.tables.ownership)
        })
        .map(|(index, _)| index)
        .collect();
    let rooted = spawn
        .launch_args()
        .iter()
        .enumerate()
        .filter_map(|(index, arg)| {
            let (root, release) = rooted_release(cx, spawn, index, arg)?;
            sole_appearance_at(block, k, root, cx.tables.ownership).then_some(RootedArgument {
                index,
                root,
                release,
            })
        })
        .collect();
    Handed { named, rooted }
}

/// The root local of the object `arg` reads a field of and the release that
/// object is owed, when the task may take it whole.
///
/// The object is the root of a chain of field reads, and everything between it
/// and the argument is owned by the one before: the root's release then takes
/// the storage the argument points into. The root is a local bound to an
/// allocation that escaped, the target neither keeps the argument nor may hand
/// back a value naming it, and the argument is one the task would otherwise
/// only borrow. Each refusal leaves the object unreleased, as before the
/// launch existed.
fn rooted_release(
    cx: &FunctionFacts<'_>,
    spawn: &HirSpawn,
    index: usize,
    arg: &HirExpr,
) -> Option<(LocalId, HandedRelease)> {
    let chain = arg.field_chain()?;
    let root = chain.root.peel_to_local()?;
    if !cx.escaped_allocs.contains(&root) {
        return None;
    }
    let every_holder_is_owned = chain.holders.iter().all(|holder| {
        holder.ty.sole_owned_class_id().is_some_and(|class| {
            cx.tables.classes.contains(&class) || cx.tables.structs.contains(&class)
        })
    });
    if !every_holder_is_owned {
        return None;
    }
    let baseline = cx.tables.baseline(&spawn.call, index, arg, &cx.local_tys);
    if baseline != ArgHandover::Lent
        || cx.tables.callee_keeps(&spawn.call, index)
        || cx.tables.result_may_borrow_arguments(&spawn.call)
    {
        return None;
    }
    match cx.tables.release_of(cx.local_tys.get(&root)?)? {
        release @ HandedRelease::Object(_) => Some((root, release)),
        HandedRelease::String
        | HandedRelease::Array(_)
        | HandedRelease::Struct(_)
        | HandedRelease::Handle(_)
        | HandedRelease::Trait(_) => None,
    }
}

/// The facts about `binding` alone: this frame obtained it (or owns it as a
/// parameter), it has a release a worker can run, and the target does not keep
/// it.
///
/// A `string` local qualifies like any other: its frame release is the
/// owned-string analysis's, which runs after this pass and refuses its
/// scope-exit free to every `string` named as a launch argument
/// (`ffi_string_ownership::disqualify`), handed or not.
fn handable(cx: &FunctionFacts<'_>, spawn: &HirSpawn, index: usize, binding: Binding) -> bool {
    let ty = match binding {
        Binding::Local(local) if cx.obtained.contains(&local) => cx.local_tys.get(&local),
        Binding::Param(param) => cx.owned_params.get(&param),
        Binding::Local(_) => None,
    };
    let Some(ty) = ty else {
        return false;
    };
    if ty.is_strong_refcounted() {
        return false;
    }
    cx.tables.release_of(ty).is_some()
        && !cx.tables.callee_keeps(&spawn.call, index)
        && !cx.tables.result_may_borrow_arguments(&spawn.call)
}
