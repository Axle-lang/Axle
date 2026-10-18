//! Which locals are array tables, and what their cells hold before the first
//! store.
//!
//! Entry: a function body. Exit: for every local declared **exactly once** with
//! an initializer whose contents are known, the cell window of its element type
//! and the join of the values the initializer puts in every cell. A local
//! declared twice, declared without an initializer, or initialised by anything
//! whose cells this module cannot enumerate (a `malloc<T>(n)` buffer holds
//! whatever the allocator left, a call result holds whatever the callee built,
//! an `uninit_ok` `T[n](v)` whose fill the transform elided holds nothing until
//! a later loop writes it) is simply absent: no entry is the conservative
//! answer.

use std::collections::{HashMap, HashSet};

use axle_hir::visitor::{walk_hir_stmt, HirVisit};
use axle_hir::{
    ArraySize, HirBlock, HirExpr, HirExprKind, HirStmt, HirStmtKind, HirType, HirVariableDecl,
    LocalId,
};

use axle_hir_facts::int::ty_range::int_type_range;
use axle_sema_kernel::interval::Interval;

use super::unbound::interval_unbound;
use crate::hir_analyses::range::RangeCtx;

/// What one table declaration establishes about its cells.
pub(super) struct Declaration {
    /// Every value the element type holds.
    pub(super) window: Interval,
    /// The join of what the initializer writes into the cells.
    pub(super) initial: Interval,
}

impl Declaration {
    /// The interval every cell holds once `stored` has been written over the
    /// initial contents.
    pub(super) fn contents(&self, stored: impl IntoIterator<Item = Interval>) -> Interval {
        Interval::cell_contents(self.initial, stored, self.window)
    }

    /// Whether `contents` says more than the element type already does.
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
    /// Anything else: the cells are not enumerable here.
    Unknown,
}

/// The join of what `init` writes into the cells of a local of type `declared`.
fn initial_contents(ctx: &RangeCtx, init: &HirExpr, declared: &HirType) -> Option<Interval> {
    let parts: Vec<Interval> = match init_form(&init.kind) {
        InitForm::Repeat(value) => vec![interval_unbound(ctx, value)],
        InitForm::Elements(elements) if fills_exactly(declared, elements.len()) => elements
            .iter()
            .map(|element| interval_unbound(ctx, element))
            .collect(),
        InitForm::Elements(_) | InitForm::Unknown => return None,
    };
    Some(Interval::join_all(parts))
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
        // `uninit_ok` means `uninit_alloc` elided the fill, so the cells hold
        // nothing until a later loop writes them — the initializer knows no
        // contents, not the repeated value.
        HirExprKind::ArrayRepeat {
            uninit_ok: false,
            value,
            ..
        } => InitForm::Repeat(value),
        HirExprKind::ArrayRepeat {
            uninit_ok: true, ..
        } => InitForm::Unknown,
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
        | HirExprKind::MallocArray(_)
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
