//! Which locals are array tables, and what their cells hold before the first
//! store.
//!
//! Entry: a function body. Exit: for every local declared **exactly once** with
//! an initializer whose contents are known, the cell window of its element type
//! and either the join of the values the initializer puts in every cell or the
//! fact that it puts none (an elided-fill `T[n](v)` whose fill the transform
//! elided: a loop proved to write every cell before any read does the filling,
//! so a cell holds only a stored value). A local declared twice, declared
//! without an initializer, or initialised by anything whose cells this module
//! cannot enumerate (a `new T[n]` that supersedes a buffer holds the replaced
//! contents; a call result holds whatever the callee built) is simply absent: no entry is the conservative
//! answer.

use std::collections::{HashMap, HashSet};

use axle_common::DataInit;
use axle_hir_core::ids::LocalId;
use axle_hir_core::ty::{ArraySize, HirType};
use axle_hir_core::verdict::FillElision;
use axle_interval::Interval;

use axle_hir::expr::{HirExpr, HirExprKind, HirNewArray};
use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind, HirVariableDecl};
use axle_hir::visitor::{walk_hir_stmt, HirVisit};

use axle_sema_facts::int::ty_range::int_type_range;

use super::unbound::interval_unbound;
use crate::hir_analyses::range::RangeCtx;

/// What the cells of a table hold between its declaration and the first store.
#[derive(Clone, Copy)]
pub(super) enum InitialCells {
    /// The initializer writes values, and this is their join.
    Known(Interval),
    /// The initializer wrote nothing: the fill was elided because a later loop
    /// writes every cell before any read, so a cell only ever holds a stored
    /// value.
    Unwritten,
}

/// What one table declaration establishes about its cells.
pub(super) struct Declaration {
    /// Every value the element type holds.
    pub(super) window: Interval,
    /// What the initializer puts in the cells.
    pub(super) initial: InitialCells,
}

impl Declaration {
    /// The interval every cell holds once `stored` has been written over the
    /// initial contents.
    pub(super) fn contents(&self, stored: impl IntoIterator<Item = Interval>) -> Interval {
        match self.initial {
            InitialCells::Known(initial) => Interval::cell_contents(initial, stored, self.window),
            InitialCells::Unwritten => Interval::stored_contents(stored, self.window),
        }
    }

    /// Whether `contents` says more than the element type already does. ⊥ is a
    /// table nothing writes, which has no cell to bound.
    pub(super) fn narrows(&self, contents: Interval) -> bool {
        !contents.is_empty() && contents != self.window
    }
}

/// The declarations of a body, by local.
pub(super) struct Declarations<'c> {
    ctx: &'c RangeCtx,
    declared: HashMap<LocalId, u32>,
    tables: HashMap<LocalId, Declaration>,
}

impl<'c> Declarations<'c> {
    /// Read every declaration in `body`.
    pub(super) fn scan(ctx: &'c RangeCtx, body: &HirBlock) -> Self {
        let mut scan = Declarations {
            ctx,
            declared: HashMap::new(),
            tables: HashMap::new(),
        };
        scan.visit_block(body);
        scan
    }

    /// The locals that are tables and have no second declaration to confuse
    /// which initializer a read can see.
    pub(super) fn candidates(&self) -> HashSet<LocalId> {
        self.tables
            .keys()
            .copied()
            .filter(|id| self.declared.get(id) == Some(&1))
            .collect()
    }

    /// The declaration of a candidate.
    pub(super) fn get(&self, id: LocalId) -> Option<&Declaration> {
        self.tables.get(&id)
    }

    fn record(&mut self, decl: &HirVariableDecl) {
        *self.declared.entry(decl.local).or_default() += 1;
        if let Some(table) = self.declaration_of(decl) {
            self.tables.insert(decl.local, table);
        }
    }

    fn declaration_of(&self, decl: &HirVariableDecl) -> Option<Declaration> {
        let init = decl.init.as_ref()?;
        let window = decl.ty.peel_indexable().and_then(int_type_range)?;
        let initial = initial_contents(self.ctx, init, &decl.ty)?;
        Some(Declaration { window, initial })
    }
}

impl HirVisit for Declarations<'_> {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        if let HirStmtKind::VariableDecl(decl) = &stmt.kind {
            self.record(decl);
        }
        walk_hir_stmt(self, stmt);
    }
}

/// How an initializer fills the cells.
enum InitForm<'a> {
    /// `T[n](v)` — every cell holds `v`.
    Repeat(&'a HirExpr),
    /// `[a, b, c]` — cell `k` holds the `k`-th element.
    Elements(&'a [HirExpr]),
    /// `T[n](v)` whose fill `unzeroed_alloc` elided: no cell holds anything
    /// until the loop it proved writes them all.
    Unwritten,
    /// `new T[n]` the allocator zeroes: every cell reads `0` until stored.
    Zeroed,
    /// Anything else: the cells are not enumerable here.
    Unknown,
}

/// The cells of a `new T[n]`. A buffer that supersedes another carries that
/// one's contents over, so its cells are not enumerable; an `Unzeroed` one is
/// written before it is read by the proof or the promise that made it so, and
/// holds only what is stored, as an elided `T[n](v)` does.
fn new_array_form(new_array: &HirNewArray) -> InitForm<'_> {
    match (&new_array.supersedes, new_array.data_init) {
        (Some(_), DataInit::Zeroed | DataInit::Unzeroed) => InitForm::Unknown,
        (None, DataInit::Zeroed) => InitForm::Zeroed,
        (None, DataInit::Unzeroed) => InitForm::Unwritten,
    }
}

/// What `init` puts into the cells of a local of type `declared`, or `None` when
/// the cells are not enumerable.
fn initial_contents(ctx: &RangeCtx, init: &HirExpr, declared: &HirType) -> Option<InitialCells> {
    let parts: Vec<Interval> = match init_form(&init.kind) {
        InitForm::Repeat(value) => vec![interval_unbound(ctx, value)],
        InitForm::Elements(elements) if fills_exactly(declared, elements.len()) => elements
            .iter()
            .map(|element| interval_unbound(ctx, element))
            .collect(),
        InitForm::Unwritten => return Some(InitialCells::Unwritten),
        InitForm::Zeroed => vec![Interval::constant(0)],
        InitForm::Elements(_) | InitForm::Unknown => return None,
    };
    Some(InitialCells::Known(Interval::join_all(parts)))
}

/// Whether a literal of `len` elements leaves no cell of `declared` unwritten.
/// A cell the literal does not name would hold whatever the allocation held.
fn fills_exactly(declared: &HirType, len: usize) -> bool {
    match declared.peel_array() {
        Some(HirType::Array {
            size: ArraySize::Static(n),
            ..
        }) => u64::try_from(len).is_ok_and(|len| len == *n),
        Some(HirType::Array {
            size: ArraySize::Dynamic,
            ..
        }) => true,
        Some(_) | None => false,
    }
}

/// Classify an initializer. Exhaustive on purpose: an expression kind added
/// later must be decided here, because the default for a shape nobody looked
/// at is "unknown cells" and that has to be a choice rather than an omission.
fn init_form(kind: &HirExprKind) -> InitForm<'_> {
    match kind {
        // `fill_elision` means the fill was elided: `unzeroed_alloc` proved a
        // later loop writes every cell before any read, or
        // `array_idioms::calloc_elision` found an exhaustive non-zero fill
        // right after the allocation. The repeated value is never in a cell,
        // and neither is anything else but a stored value.
        HirExprKind::ArrayRepeat {
            fill_elision: FillElision::Written,
            value,
            ..
        } => InitForm::Repeat(value),
        HirExprKind::ArrayRepeat {
            fill_elision: FillElision::Elided,
            ..
        } => InitForm::Unwritten,
        HirExprKind::NewArray(new_array) => new_array_form(new_array),
        HirExprKind::ArrayInit(elements) => InitForm::Elements(elements),
        HirExprKind::HeapArrayInit { elements, .. } => InitForm::Elements(elements),
        HirExprKind::IntLiteral(_)
        | HirExprKind::LayoutQuery(_)
        | HirExprKind::FloatLiteral(_)
        | HirExprKind::BoolLiteral(_)
        | HirExprKind::CharLiteral(_)
        | HirExprKind::StringLiteral(_)
        | HirExprKind::NullLiteral
        | HirExprKind::Local(_)
        | HirExprKind::Param(_)
        | HirExprKind::Global(_)
        | HirExprKind::Field(_)
        | HirExprKind::SafeField(_)
        | HirExprKind::Index(_)
        | HirExprKind::ArrayLen(_)
        | HirExprKind::ScopedPath { .. }
        | HirExprKind::EnumCtor { .. }
        | HirExprKind::SelfExpr
        | HirExprKind::ArithBinary(_)
        | HirExprKind::CmpBinary(_)
        | HirExprKind::LogicBinary(_)
        | HirExprKind::BitBinary(_)
        | HirExprKind::RangeBinary(_)
        | HirExprKind::StringConcat { .. }
        | HirExprKind::Unary(_)
        | HirExprKind::Call(_)
        | HirExprKind::StackAlloc(_)
        | HirExprKind::ArenaAlloc(_)
        | HirExprKind::HeapAlloc(_)
        | HirExprKind::SharedAlloc(_)
        | HirExprKind::StructInit(_)
        | HirExprKind::ArrayConcat { .. }
        | HirExprKind::TupleInit(_)
        | HirExprKind::TupleAccess { .. }
        | HirExprKind::Block(_)
        | HirExprKind::Ternary(_)
        | HirExprKind::Match(_)
        | HirExprKind::MatchType(_)
        | HirExprKind::NullCoalesce(_)
        | HirExprKind::Assign(_)
        | HirExprKind::Compound(_)
        | HirExprKind::IncDec(_)
        | HirExprKind::Deref(_)
        | HirExprKind::AddrOf(_)
        | HirExprKind::RefcountInc { .. }
        | HirExprKind::RefcountDec { .. }
        | HirExprKind::ShareOwned(_)
        | HirExprKind::TryUnwrapShared(_)
        | HirExprKind::Downgrade(_)
        | HirExprKind::UpgradeWeak(_)
        | HirExprKind::WeakDec(_)
        | HirExprKind::Cast(_)
        | HirExprKind::TypeCheck(_)
        | HirExprKind::Spawn(_)
        | HirExprKind::AsyncBlock(_)
        | HirExprKind::Await(_)
        | HirExprKind::HandleIsDone(_)
        | HirExprKind::HandleIsAlive(_)
        | HirExprKind::AwaitTimeout(_)
        | HirExprKind::CoroCreate(_)
        | HirExprKind::JoinCreate(_)
        | HirExprKind::Lambda(_)
        | HirExprKind::FnValue(_)
        | HirExprKind::Closure(_)
        | HirExprKind::EnvCapture(_)
        | HirExprKind::Prefetch(_)
        | HirExprKind::Error => InitForm::Unknown,
    }
}
