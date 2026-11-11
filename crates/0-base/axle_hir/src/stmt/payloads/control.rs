//! Control-flow statement payloads: declarations, `if`, `throw`, `try`/`catch`, `synchronized`, `super(...)` and nested items.

use axle_common::Mutability;
use axle_diagnostics::Span;

use crate::expr::{HirExpr, WithheldLevel};
use crate::ids::{FunctionId, LocalId, TypeId};
use crate::stmt::{HirBlock, HirStmt};
use crate::ty::HirType;
use crate::verdict::MonitorExclusion;

/// `throw expr;` payload. `thrown_class` is the resolved class id
/// after sema peels pointer/nullable wrappers off `value.ty` — the
/// id codegen passes to `__axle_throw`. `None` for non-class throws
/// (the abort path doesn't need a class id, and the dispatch chain
/// treats it as "doesn't match any catch"). Sema's `stmt::exceptions`
/// is the sole writer.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct HirThrowStmt {
    pub value: HirExpr,
    pub thrown_class: Option<TypeId>,
    /// `true` when the throwing frame is the thrown object's sole owner, so
    /// nothing else will release it once the throw has handed it on. Stamped
    /// by `drop_insertion`, from its per-name release records: an allocation
    /// made here, a call proven to hand storage over, or a name this frame both holds the
    /// release for and acquired. Holding alone is not ownership — a local bound
    /// to a container's field is filed against that field's backing, and the
    /// container's destructor releases the same object. A borrowed parameter
    /// and a `catch` binding hold no release at all. All three stay `false`:
    /// a leak, never a double free.
    ///
    /// Read only by the lowering that hands no pointer on: a stdlib exception
    /// leaves the frame through `axle_native_throw(name, message)`, so the
    /// instance has no later owner and the throw site is the last place it can
    /// be released. Every other lowering gives the runtime the pointer, and the
    /// `catch` releases it (`HirCatchClause::binding_owned`).
    #[serde(default)]
    pub value_owned: bool,
    /// The releases this exception owes each time it leaves an enclosing `try`
    /// unhandled, one level per `try`, innermost first: the owned locals
    /// declared before that `try` and after the one around it. What the
    /// receiving `try` body declared is released by ordinary statements ahead
    /// of the `throw`; these cannot be, because a handler or a `finally` of the
    /// frame may still read them. Empty when no `try` of the frame receives the
    /// exception.
    ///
    /// Written through [`Self::set_withheld`] by `drop_insertion` alone. Not
    /// persisted: the statements name the locals and node ids of one
    /// compilation.
    #[serde(skip)]
    pub withheld: Vec<WithheldLevel>,
}

impl HirThrowStmt {
    /// Stamp [`Self::withheld`] — the fact's one write door (CONV-040).
    pub fn set_withheld(&mut self, withheld: Vec<WithheldLevel>) {
        self.withheld = withheld;
    }
}

/// Variable declaration payload — `let` / `const`.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct HirVariableDecl {
    pub local: LocalId,
    pub name: String,
    pub ty: HirType,
    pub init: Option<HirExpr>,
    pub mutability: Mutability,
}

/// `if` statement payload with an optional `else` / `else if` arm.
///
/// The single `else_arm` makes "block vs else-if" a sum type: an `if`
/// can carry a terminal `else { … }` **or** an `else if …` chain **or**
/// nothing — never both at once (the illegal state a separate
/// `(else_block, else_if)` pair could represent is now unrepresentable).
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct HirIfStmt {
    pub condition: HirExpr,
    pub then_block: HirBlock,
    pub else_arm: Option<HirElse>,
}

impl HirIfStmt {
    /// `true` when this `if` carries any `else` / `else if` arm.
    pub fn has_else(&self) -> bool {
        self.else_arm.is_some()
    }

    /// The else arm as a borrowed view, or `None` for a bare `if`.
    pub fn else_branch(&self) -> Option<HirElseRef<'_>> {
        match &self.else_arm {
            Some(HirElse::Block(block)) => Some(HirElseRef::Block(block)),
            Some(HirElse::ElseIf(stmt)) => Some(HirElseRef::ElseIf(stmt)),
            None => None,
        }
    }

    /// The terminal `else { … }` block, if the else arm is a block
    /// (`None` for a bare `if` or an `else if` chain).
    pub fn else_block(&self) -> Option<&HirBlock> {
        // Exhaustive (no `_`): a new `HirElse` variant must be classified
        // here rather than silently returning `None`.
        match &self.else_arm {
            Some(HirElse::Block(block)) => Some(block),
            Some(HirElse::ElseIf(_)) | None => None,
        }
    }

    /// The `else if …` chain, if the else arm is one (`None` for a bare
    /// `if` or a terminal `else` block).
    pub fn else_if(&self) -> Option<&HirStmt> {
        match &self.else_arm {
            Some(HirElse::ElseIf(stmt)) => Some(stmt),
            Some(HirElse::Block(_)) | None => None,
        }
    }
}

/// The else arm of an `if`: a terminal block or an `else if` chain.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub enum HirElse {
    /// A terminal `else { … }` block.
    Block(HirBlock),
    /// An `else if …` chain, carried as the nested `if` statement.
    ElseIf(Box<HirStmt>),
}

/// Borrowed view of an `if`'s else arm. Mirror of [`HirElse`] holding
/// references, returned by [`HirIfStmt::else_branch`].
pub enum HirElseRef<'a> {
    /// A terminal `else { … }` block.
    Block(&'a HirBlock),
    /// An `else if …` chain, carried as the nested `if` statement.
    ElseIf(&'a HirStmt),
}

/// Which arm of an `if` is provably always-cold — leaves the enclosing
/// function via `throw`, or unconditionally calls a `cold` (always-throw)
/// function, on **every** path through that arm.
///
/// Stamped per-`if` (keyed by the condition node) into
/// [`crate::HirProgram::cold_if_arms`] by
/// `axle_sema::hir_analyses::cold_fn`, and read by codegen's
/// `stmt::if_stmt` lowering, which attaches a `!prof` `branch_weights`
/// node skewing the optimiser's block layout away from the cold arm.
///
/// Advisory only: the weight steers LLVM's layout / inlining heuristics
/// and never changes program semantics, so a wrong or missing value can
/// only pessimise, never miscompile. `Neither` — the default, and the
/// value when **both** arms or **no** arm is cold — attaches no metadata
/// (a branch with two cold arms gains nothing from a weight).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ColdArm {
    /// Neither arm is provably always-cold, or both are — no useful weight.
    #[default]
    Neither,
    /// The `then` block is provably always-cold; the false edge is hot.
    Then,
    /// The `else` arm is provably always-cold; the true edge is hot.
    Else,
}

/// `try { try_block } catch e : T { body } … finally { body }` payload.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct HirTryCatchStmt {
    pub try_block: HirBlock,
    pub catches: Vec<HirCatchClause>,
    /// Optional `finally` block — codegen emits it on every exit path
    /// (normal completion, each catch handler, and the rethrow/unwind
    /// path when no catch matches).
    pub finally_block: Option<HirBlock>,
    /// Whether the dispatch chain can fall through every clause — written
    /// through [`Self::set_rethrow`] by `hir_analyses::call_effects` alone.
    /// Not persisted: it is derived from the classes the program numbered.
    #[serde(skip)]
    pub rethrow: crate::Rethrow,
}

impl HirTryCatchStmt {
    /// Stamp [`Self::rethrow`] — the fact's one write door (CONV-040).
    pub fn set_rethrow(&mut self, rethrow: crate::Rethrow) {
        self.rethrow = rethrow;
    }
}

/// One `catch variable : T { body }` clause (or `catch v : X | Y` —
/// `exception_types` then holds each union member). The bound
/// variable's type is the single type when there's one, else the
/// common `Exception` base.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct HirCatchClause {
    pub exception_types: Vec<HirType>,
    pub variable: LocalId,
    pub variable_name: String,
    pub body: HirBlock,
    pub span: Span,
    /// Frame-field index the catch binding was promoted to when its
    /// enclosing function is an `async fn`, `None` otherwise. Stamped
    /// by `async_lowering::rewrite` (which also redirects every read of
    /// the binding to that same frame field); codegen reads it to store
    /// the caught exception pointer into the frame slot the rewritten
    /// reads GEP from, instead of a per-invocation entry alloca that a
    /// resume across a suspension would not preserve.
    #[serde(default)]
    pub frame_field: Option<u32>,
    /// `true` when sema proved the caught exception pointer does **not**
    /// escape the handler — the binding is only read to reach its fields
    /// (`e.message`) and is never aliased into storage that outlives the
    /// catch, so the handler is the caught object's single owner and
    /// codegen frees it at the handler's normal-completion edge
    /// (`hir_codegen::exceptions::dispatch`). `false` (the conservative
    /// default) leaves the object unfreed — a leak, but never a dangling
    /// alias — when the binding may escape or the fact was not analysed.
    /// Stamped by `hir_builder`'s try/catch lowering.
    #[serde(default)]
    pub binding_owned: bool,
}

/// `synchronized (lock) { body }` payload — the parenthesised lock is
/// required, so the field is never absent.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct HirSynchronizedStmt {
    pub lock: HirExpr,
    pub body: HirBlock,
    /// Whether the exclusion this block asks for can be observed by anything —
    /// written through [`Self::set_exclusion`] by
    /// `hir_analyses::memory::monitor_exclusion` alone.
    ///
    /// The monitor is keyed on the address `lock` evaluates to, so it buys
    /// nothing when that address cannot leave the frame that made it. The
    /// analysis proves the operand is one; codegen then emits neither the lock
    /// nor its cleanup. Defaults to [`MonitorExclusion::Observable`], so a site
    /// no analysis reached takes the monitor.
    pub exclusion: MonitorExclusion,
}

impl HirSynchronizedStmt {
    /// Stamp [`Self::exclusion`] — the fact's one write door (CONV-040).
    pub fn set_exclusion(&mut self, exclusion: MonitorExclusion) {
        self.exclusion = exclusion;
    }
}

/// `super(args);` payload — inside a derived-class constructor.
///
/// Sema resolves the base constructor once at lowering time so codegen
/// reads it directly instead of re-walking the `constructors` index on
/// every site. `base_ctor` stays `Option` so a diagnostic-only path
/// (e.g. `super(...)` outside a derived class — already E0001'd) can
/// produce well-formed HIR with a `None` placeholder.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct HirSuperCall {
    pub args: Vec<HirExpr>,
    /// Resolved base-class constructor. `None` when the surrounding
    /// context has no base or the base has no `__ctor` registered;
    /// codegen falls back to the `constructors` index on that path.
    pub base_ctor: Option<FunctionId>,
}

/// Reference to a declaration that appears nested inside a block.
/// The actual declaration is stored on `HirProgram`; this carrier
/// keeps the statement list homogeneous.
///
/// The specific kind (function / struct / class / …) is resolved
/// via the respective id — only one of the optional ids is set.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum NestedItemRef {
    Function(FunctionId),
    Type(TypeId),
}
