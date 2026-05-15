//! `HirExpr` — typed expression nodes produced by sema and consumed
//! by codegen / memory analyses.
//!
//! Every `HirExpr` carries:
//! - `id: HirNodeId` — stable identifier, distinct from AST NodeId.
//! - `span: Span` — source location (may be anonymous for synthesised nodes).
//! - `ty: HirType` — **always present**, never `Option`. Sema
//!   guarantees completeness before handing the HIR downstream.
//! - `kind: HirExprKind` — the variant.
//!
//! Notable design choices:
//!
//! - Literals carry their classified type implicitly via `ty`, but the
//!   variant name still names the primitive kind (`IntLiteral(i64)`,
//!   `FloatLiteral(f64)`, …).
//! - Binary operators are split per family (`ArithBinary`, `CmpBinary`,
//!   `LogicBinary`, `BitBinary`, `RangeBinary`). String concatenation
//!   is a first-class variant (`StringConcat`), not an overloaded
//!   `Add`.
//! - Allocation is split by storage (`StackAlloc`, `ArenaAlloc`,
//!   `HeapAlloc`, `MallocArray`). Codegen dispatches on the variant;
//!   it doesn't re-derive the decision.
//! - A call's target is an enum (`HirCallTarget`) already resolved by
//!   sema — function / method / builtin / constructor / lambda / import.

use crate::ids::{
    ArenaId, BuiltinId, FunctionId, GlobalId, HirNodeId, ImportId, LambdaId, LocalId, MethodId,
    ParamId, StringId, TypeId,
};
use crate::ops::{ArithOp, BitOp, CastKind, CmpOp, LogicOp, UnaryOp};
use crate::ty::HirType;
use axle_diagnostics::Span;

/// A typed expression node.
#[derive(Debug, Clone)]
pub struct HirExpr {
    pub id: HirNodeId,
    pub span: Span,
    pub ty: HirType,
    pub kind: HirExprKind,
}

impl HirExpr {
    pub fn new(id: HirNodeId, span: Span, ty: HirType, kind: HirExprKind) -> Self {
        Self { id, span, ty, kind }
    }

    /// Construct an `Error` placeholder expression — used when sema
    /// has already reported a diagnostic on this node but wants to
    /// keep walking the rest of the tree.
    pub fn error(id: HirNodeId, span: Span, ty: HirType) -> Self {
        Self {
            id,
            span,
            ty,
            kind: HirExprKind::Error,
        }
    }

    /// `true` iff `self` is a side-effect-free arithmetic / read tree
    /// over locals, params, literals, and `this`. The accepted shape
    /// is recursive over `Unary` / `ArithBinary` / `CmpBinary` /
    /// `BitBinary` operands; everything else (`Call`, allocations,
    /// `Index` / `Field`, branches, …) returns `false`.
    ///
    /// Both `axle_sema::hir_builder::inline_trivial` (purity gate
    /// for substituting a callee body) and
    /// `axle_codegen::hir_codegen::inline_hint` (gate for tagging
    /// `alwaysinline`) consume this single predicate so adding a new
    /// `HirExprKind` variant forces the decision at one site —
    /// the previous duplicate copies were marked "must mirror" but
    /// nothing enforced it.
    pub fn is_pure_arith_leaf(&self) -> bool {
        let Some(children) = self.trivial_leaf_children() else {
            return false;
        };
        children.iter().all(|c| c.is_pure_arith_leaf())
    }

    /// Children of a trivial-leaf expression that downstream
    /// transformations (`rewrite_params_in_place`,
    /// `renumber_in_place`, …) must recurse into.
    ///
    /// Returns:
    /// - `None` — `self` is **outside** the trivial-leaf whitelist;
    ///   callers reject the whole expression.
    /// - `Some(vec![])` — pure leaf (literal / `Local` / `Param` /
    ///   `This`); no children to recurse into.
    /// - `Some(...)` — recursive case (`Unary`, `ArithBinary`,
    ///   `CmpBinary`, `BitBinary`); children to descend into.
    ///
    /// Single source of truth so a new variant joining the whitelist
    /// only needs to update one match arm here. Mirror in
    /// [`Self::trivial_leaf_children_mut`] keeps the same shape.
    pub fn trivial_leaf_children(&self) -> Option<Vec<&HirExpr>> {
        match &self.kind {
            HirExprKind::IntLiteral(_)
            | HirExprKind::FloatLiteral(_)
            | HirExprKind::BoolLiteral(_)
            | HirExprKind::CharLiteral(_)
            | HirExprKind::Local(_)
            | HirExprKind::Param(_)
            | HirExprKind::This => Some(Vec::new()),
            HirExprKind::Unary(u) => Some(vec![&u.operand]),
            HirExprKind::ArithBinary(ab) => Some(vec![&ab.lhs, &ab.rhs]),
            HirExprKind::CmpBinary(cb) => Some(vec![&cb.lhs, &cb.rhs]),
            HirExprKind::BitBinary(bb) => Some(vec![&bb.lhs, &bb.rhs]),
            // All other variants exit the trivial-leaf whitelist.
            // Listed explicitly so the workspace
            // `wildcard_enum_match_arm = deny` lint catches drift
            // when a new variant joins HirExprKind: the build breaks
            // until the maintainer decides whether the new shape is
            // a leaf, a parent, or non-trivial.
            HirExprKind::StringLiteral(_)
            | HirExprKind::NullLiteral
            | HirExprKind::Global(_)
            | HirExprKind::Field(_)
            | HirExprKind::SafeField(_)
            | HirExprKind::Index(_)
            | HirExprKind::ScopedPath { .. }
            | HirExprKind::LogicBinary(_)
            | HirExprKind::RangeBinary(_)
            | HirExprKind::StringConcat { .. }
            | HirExprKind::Call(_)
            | HirExprKind::StackAlloc(_)
            | HirExprKind::ArenaAlloc(_)
            | HirExprKind::HeapAlloc(_)
            | HirExprKind::SharedAlloc(_)
            | HirExprKind::MallocArray(_)
            | HirExprKind::StructInit(_)
            | HirExprKind::ArrayInit(_)
            | HirExprKind::ArrayRepeat { .. }
            | HirExprKind::TupleInit(_)
            | HirExprKind::TupleAccess { .. }
            | HirExprKind::Block(_)
            | HirExprKind::If(_)
            | HirExprKind::Ternary(_)
            | HirExprKind::Match(_)
            | HirExprKind::Assign(_)
            | HirExprKind::Compound(_)
            | HirExprKind::IncDec(_)
            | HirExprKind::Deref(_)
            | HirExprKind::AddrOf(_)
            | HirExprKind::RefcountInc(_)
            | HirExprKind::RefcountDec(_)
            | HirExprKind::Cast(_)
            | HirExprKind::TypeCheck(_)
            | HirExprKind::Spawn(_)
            | HirExprKind::AsyncBlock(_)
            | HirExprKind::Await(_)
            | HirExprKind::Lambda(_)
            | HirExprKind::NullCoalesce(_)
            | HirExprKind::Error => None,
        }
    }

    /// `&mut` mirror of [`Self::trivial_leaf_children`]. The returned
    /// `Vec` borrows from `self`, so callers consume children
    /// in-place without re-matching the variant.
    pub fn trivial_leaf_children_mut(&mut self) -> Option<Vec<&mut HirExpr>> {
        match &mut self.kind {
            HirExprKind::IntLiteral(_)
            | HirExprKind::FloatLiteral(_)
            | HirExprKind::BoolLiteral(_)
            | HirExprKind::CharLiteral(_)
            | HirExprKind::Local(_)
            | HirExprKind::Param(_)
            | HirExprKind::This => Some(Vec::new()),
            HirExprKind::Unary(u) => Some(vec![&mut u.operand]),
            HirExprKind::ArithBinary(ab) => Some(vec![&mut ab.lhs, &mut ab.rhs]),
            HirExprKind::CmpBinary(cb) => Some(vec![&mut cb.lhs, &mut cb.rhs]),
            HirExprKind::BitBinary(bb) => Some(vec![&mut bb.lhs, &mut bb.rhs]),
            // Mirror of `trivial_leaf_children`: list every
            // non-trivial variant so the deny-lint flags drift.
            HirExprKind::StringLiteral(_)
            | HirExprKind::NullLiteral
            | HirExprKind::Global(_)
            | HirExprKind::Field(_)
            | HirExprKind::SafeField(_)
            | HirExprKind::Index(_)
            | HirExprKind::ScopedPath { .. }
            | HirExprKind::LogicBinary(_)
            | HirExprKind::RangeBinary(_)
            | HirExprKind::StringConcat { .. }
            | HirExprKind::Call(_)
            | HirExprKind::StackAlloc(_)
            | HirExprKind::ArenaAlloc(_)
            | HirExprKind::HeapAlloc(_)
            | HirExprKind::SharedAlloc(_)
            | HirExprKind::MallocArray(_)
            | HirExprKind::StructInit(_)
            | HirExprKind::ArrayInit(_)
            | HirExprKind::ArrayRepeat { .. }
            | HirExprKind::TupleInit(_)
            | HirExprKind::TupleAccess { .. }
            | HirExprKind::Block(_)
            | HirExprKind::If(_)
            | HirExprKind::Ternary(_)
            | HirExprKind::Match(_)
            | HirExprKind::Assign(_)
            | HirExprKind::Compound(_)
            | HirExprKind::IncDec(_)
            | HirExprKind::Deref(_)
            | HirExprKind::AddrOf(_)
            | HirExprKind::RefcountInc(_)
            | HirExprKind::RefcountDec(_)
            | HirExprKind::Cast(_)
            | HirExprKind::TypeCheck(_)
            | HirExprKind::Spawn(_)
            | HirExprKind::AsyncBlock(_)
            | HirExprKind::Await(_)
            | HirExprKind::Lambda(_)
            | HirExprKind::NullCoalesce(_)
            | HirExprKind::Error => None,
        }
    }
}

/// Discriminant of the expression. `Box<HirExpr>` is used
/// everywhere a sub-expression appears to keep variant size small.
#[derive(Debug, Clone)]
pub enum HirExprKind {
    // === Literals (type lives on HirExpr.ty) ===
    IntLiteral(i64),
    FloatLiteral(f64),
    BoolLiteral(bool),
    CharLiteral(char),
    /// Interned string. Actual bytes live on `HirProgram.strings`.
    StringLiteral(StringId),
    /// `null` — the containing `HirExpr.ty` describes what kind of
    /// null (nullable pointer, option-like, …).
    NullLiteral,

    // === Variable references ===
    /// Read a local binding.
    Local(LocalId),
    /// Read a parameter.
    Param(ParamId),
    /// Read a top-level `let` / `const` global. Distinct variant
    /// from [`HirExprKind::Local`] so globals don't share a sentinel
    /// local id. Codegen looks up the backing LLVM global by the
    /// name registered in `preregister_ids`.
    Global(GlobalId),
    /// `receiver.field` where `field` is the i-th declared field of
    /// the class/struct whose id is `origin`.
    Field(HirFieldExpr),
    /// `receiver?.field` — null-guarded field access. Distinct from
    /// [`HirExprKind::Field`] so codegen can emit the
    /// `if receiver == null then null else load` guard explicitly.
    /// Shares the same shape as [`HirFieldExpr`].
    SafeField(HirFieldExpr),
    /// `receiver[idx]` — array / pointer indexing.
    Index(HirIndexExpr),
    /// `Namespace::name` — enum variant or associated constant.
    ScopedPath {
        namespace: TypeId,
        name: String,
    },
    /// `this` / `self`.
    This,

    // === Operators (partitioned by family) ===
    ArithBinary(HirArithBinary),
    CmpBinary(HirCmpBinary),
    /// Short-circuit `&&` / `||`. Kept separate because codegen must
    /// emit branching, unlike the eager `BitBinary`.
    LogicBinary(HirLogicBinary),
    BitBinary(HirBitBinary),
    RangeBinary(HirRangeBinary),
    /// First-class concatenation of `String`-typed parts. Replaces the
    /// AST's `Binary(Add, String, …)` overload and absorbs
    /// `StringInterpolation`.
    StringConcat {
        parts: Vec<HirExpr>,
    },
    Unary(HirUnaryExpr),

    // === Calls ===
    /// Target already resolved by sema — codegen does no additional
    /// name lookup.
    Call(HirCallExpr),

    // === Allocation (storage chosen by sema / pass5) ===
    /// Allocate on the stack (alloca). Dropped at function return.
    StackAlloc(HirAllocation),
    /// Allocate in an arena scope.
    ArenaAlloc(HirArenaAllocation),
    /// malloc'd; refcount-init emitted elsewhere for shared allocations.
    HeapAlloc(HirAllocation),
    /// `shared<T>` — reference-counted allocation via `axle_shared_alloc`.
    /// The runtime prepends a 16-byte `{strong, weak}` header before user
    /// data; dropping decrements the strong count and frees when it hits 0.
    SharedAlloc(HirAllocation),
    /// `malloc<T>(count)` — typed-count array allocation.
    MallocArray(HirMallocArray),
    /// Struct literal: `StructName { field: value, … }`.
    StructInit(HirStructInit),
    /// `[a, b, c]` array literal.
    ArrayInit(Vec<HirExpr>),
    /// `T[count]` / `T[count](value)` typed-array constructor (the
    /// surface form is normalised in the parser — see
    /// `axle_ast::ExpressionKind::ArrayRepeat`). The HIR type is
    /// `HeapOwned<elem>` because sema heap-allocates these arrays
    /// rather than letting them inflate the caller's stack frame.
    ///
    /// `uninit_ok` is set by the `uninit_alloc` sema transform when
    /// the allocation is provably overwritten in full by an
    /// immediately-following `for (i of 0..count) arr[i] = …` loop
    /// before any read of `arr` — codegen can then skip the
    /// zero-fill and emit `malloc` instead of `calloc`/`memset`.
    /// Default is `false` (conservative): every fresh ArrayRepeat
    /// keeps zero-init semantics until the transform proves it safe
    /// to drop.
    ArrayRepeat {
        value: Box<HirExpr>,
        count: Box<HirExpr>,
        uninit_ok: bool,
    },
    /// `(a, b)` tuple literal.
    TupleInit(Vec<HirExpr>),
    /// `tuple.N` — read element `index` of a tuple value. `index` is
    /// validated in bounds against the base's `HirType::Tuple` arity
    /// during lowering, so codegen can `extractvalue` unconditionally.
    TupleAccess {
        base: Box<HirExpr>,
        index: u32,
    },

    // === Control flow as expression ===
    Block(Box<crate::stmt::HirBlock>),
    If(HirConditional),
    Ternary(HirConditional),
    Match(HirMatch),
    /// `lhs ?? rhs` — null coalesce. Evaluates `lhs` once; when it
    /// is non-null, returns it as-is, otherwise evaluates and
    /// returns `rhs`. Sema requires `lhs` to be pointer-like
    /// (HeapOwned / HeapShared / Borrow / Nullable / class type).
    /// Codegen lowers to a diamond with the null check and a phi
    /// at the merge so `lhs` is evaluated exactly once.
    NullCoalesce(HirNullCoalesce),

    // === Assignment (also expression position) ===
    Assign(HirAssignExpr),
    /// Compound `x += 1` / `x |= 1`. Sema classifies `op` as either
    /// the arithmetic family (`+=`, `-=`, …) or the bitwise family
    /// (`|=`, `&=`, `^=`, `<<=`, `>>=`); both branches share the
    /// read-modify-write codegen path so side-effecting subexpressions
    /// in the target (e.g. `arr[f()] |= 1`) are evaluated exactly once.
    Compound(HirCompoundExpr),
    /// `x++`, `x--`, `++x`, `--x`.
    IncDec(HirIncDecExpr),

    // === Memory ===
    Deref(Box<HirExpr>),
    AddrOf(Box<HirExpr>),
    /// Compiler-inserted: increment refcount when a `shared<T>` value
    /// is stored into a collection.
    RefcountInc(Box<HirExpr>),
    /// Compiler-inserted: decrement refcount when a `shared<T>` value
    /// leaves a collection.
    RefcountDec(Box<HirExpr>),

    // === Cast / type-check ===
    Cast(HirCastExpr),
    TypeCheck(HirTypeCheck),

    // === Concurrency ===
    Spawn(Box<HirExpr>),
    AsyncBlock(Box<crate::stmt::HirBlock>),
    Await(HirAwait),

    // === Lambdas ===
    /// Lambda body lives on `HirProgram.lambdas[id]`.
    Lambda(LambdaId),

    // === Error recovery ===
    /// Sema emitted a diagnostic on this node but kept the tree
    /// walkable. Codegen should not see this in a valid
    /// [`crate::TypedProgram`].
    Error,
}

/// Field-initialiser for a struct literal.
#[derive(Debug, Clone)]
pub struct HirFieldInit {
    pub index: u32,
    pub value: HirExpr,
    pub span: Span,
}

/// Payload shared by `HeapAlloc`, `StackAlloc`, `SharedAlloc` — the
/// allocation kind is discriminated by the enclosing `HirExprKind`
/// variant.
#[derive(Debug, Clone)]
pub struct HirAllocation {
    pub ty: TypeId,
    pub args: Vec<HirExpr>,
}

/// Payload for `ArenaAlloc` — like `HirAllocation` plus the arena
/// id the object is pinned to.
#[derive(Debug, Clone)]
pub struct HirArenaAllocation {
    pub ty: TypeId,
    pub args: Vec<HirExpr>,
    pub arena: ArenaId,
}

/// Eager arithmetic binary operator payload.
#[derive(Debug, Clone)]
pub struct HirArithBinary {
    pub op: ArithOp,
    pub lhs: Box<HirExpr>,
    pub rhs: Box<HirExpr>,
}

/// Comparison binary operator payload.
#[derive(Debug, Clone)]
pub struct HirCmpBinary {
    pub op: CmpOp,
    pub lhs: Box<HirExpr>,
    pub rhs: Box<HirExpr>,
}

/// Short-circuit logical binary operator payload (`&&` / `||`).
#[derive(Debug, Clone)]
pub struct HirLogicBinary {
    pub op: LogicOp,
    pub lhs: Box<HirExpr>,
    pub rhs: Box<HirExpr>,
}

/// Bit-wise binary operator payload.
#[derive(Debug, Clone)]
pub struct HirBitBinary {
    pub op: BitOp,
    pub lhs: Box<HirExpr>,
    pub rhs: Box<HirExpr>,
}

/// Range expression payload — `lo..hi` or `lo..=hi`.
#[derive(Debug, Clone)]
pub struct HirRangeBinary {
    pub inclusive: bool,
    pub lo: Box<HirExpr>,
    pub hi: Box<HirExpr>,
}

/// Field access payload — `receiver.field` where `index` is the
/// position of the field within the type identified by `origin`.
#[derive(Debug, Clone)]
pub struct HirFieldExpr {
    pub receiver: Box<HirExpr>,
    pub index: u32,
    pub origin: TypeId,
}

/// Array / pointer index payload — `receiver[idx]`.
#[derive(Debug, Clone)]
pub struct HirIndexExpr {
    pub receiver: Box<HirExpr>,
    pub idx: Box<HirExpr>,
}

/// `lhs ?? rhs` payload. Lowered by codegen with single evaluation
/// of `lhs` (the result feeds both the null check and the
/// non-null path).
#[derive(Debug, Clone)]
pub struct HirNullCoalesce {
    pub lhs: Box<HirExpr>,
    pub rhs: Box<HirExpr>,
}

/// Payload shared by `If` and `Ternary` expressions — a condition plus
/// two equal-typed branches.
#[derive(Debug, Clone)]
pub struct HirConditional {
    pub cond: Box<HirExpr>,
    pub then_expr: Box<HirExpr>,
    pub else_expr: Box<HirExpr>,
}

/// `match scrutinee { arms… }` payload.
#[derive(Debug, Clone)]
pub struct HirMatch {
    pub scrutinee: Box<HirExpr>,
    pub arms: Vec<HirMatchArm>,
}

/// Call payload. `target` is already resolved by sema; codegen does
/// no additional name lookup.
#[derive(Debug, Clone)]
pub struct HirCallExpr {
    pub target: HirCallTarget,
    pub args: Vec<HirExpr>,
}

/// Struct literal payload — `StructName { field: value, … }`.
#[derive(Debug, Clone)]
pub struct HirStructInit {
    pub ty: TypeId,
    pub fields: Vec<HirFieldInit>,
}

/// Assignment payload — `target = value`.
#[derive(Debug, Clone)]
pub struct HirAssignExpr {
    pub target: HirLValue,
    pub value: Box<HirExpr>,
}

/// Compound assignment payload — `target <op>= value`.
#[derive(Debug, Clone)]
pub struct HirCompoundExpr {
    pub op: CompoundOp,
    pub target: HirLValue,
    pub value: Box<HirExpr>,
}

/// Operator family carried by [`HirCompoundExpr`] — either an
/// arithmetic op (`+=`, `-=`, `*=`, `/=`, `%=`) or a bitwise op
/// (`|=`, `&=`, `^=`, `<<=`, `>>=`). Unifying both under one HIR
/// variant lets codegen reuse the single read-modify-write path
/// (one `lvalue_ptr` evaluation, one load, one store) for both
/// families — previously the bitwise compound desugared to a full
/// `Assign(BitBinary(target_read, rhs))` which re-evaluated any
/// side effects in the target's index / field path twice.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompoundOp {
    Arith(ArithOp),
    Bit(BitOp),
}

/// Increment / decrement payload — `x++`, `x--`, `++x`, `--x`.
#[derive(Debug, Clone)]
pub struct HirIncDecExpr {
    pub target: HirLValue,
    pub op: IncDecOp,
}

/// Unary operator payload — `-x`, `!x`, `~x`.
#[derive(Debug, Clone)]
pub struct HirUnaryExpr {
    pub op: UnaryOp,
    pub operand: Box<HirExpr>,
}

/// `malloc<T>(count)` — typed array allocation payload.
#[derive(Debug, Clone)]
pub struct HirMallocArray {
    pub elem: HirType,
    pub count: Box<HirExpr>,
}

/// `expr as T` — type cast payload.
#[derive(Debug, Clone)]
pub struct HirCastExpr {
    pub expr: Box<HirExpr>,
    pub to: HirType,
    pub kind: CastKind,
}

/// `expr is T` / `expr !is T` — runtime type check payload.
#[derive(Debug, Clone)]
pub struct HirTypeCheck {
    pub expr: Box<HirExpr>,
    pub against: TypeId,
    pub negated: bool,
}

/// `await future [timeout]` payload.
#[derive(Debug, Clone)]
pub struct HirAwait {
    pub future: Box<HirExpr>,
    pub timeout: Option<Box<HirExpr>>,
}

/// Which callable a `Call` resolves to.
///
/// Variant support asymmetry: `Function` / `Method` / `Constructor`
/// / `Builtin` are fully supported. `Lambda` and `Import` are
/// accepted by sema (so analysis on partial programs keeps walking)
/// but rejected by `axle_codegen::hir_codegen::calls` with
/// `Unsupported(call_target_not_implemented(...))`. The HIR is
/// deliberately more expressive than the backend so closure
/// conversion / link-time import resolution can land independently
/// without retooling the IR shape.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HirCallTarget {
    /// Top-level function.
    Function(FunctionId),
    /// Method on a class/interface.
    Method { class: TypeId, method: MethodId },
    /// Built-in function (`print`, `println`, …).
    Builtin(BuiltinId),
    /// Constructor for a class.
    Constructor(TypeId),
    /// Closure captured as a local. **Codegen rejects.**
    Lambda(LocalId),
    /// Imported symbol, resolved at link time. **Codegen rejects.**
    Import(ImportId),
}

/// Left-hand side of an assignment / compound-assignment / inc-dec.
#[derive(Debug, Clone)]
pub enum HirLValue {
    Local(LocalId),
    Param(ParamId),
    Field {
        receiver: Box<HirExpr>,
        index: u32,
        origin: TypeId,
    },
    Index {
        receiver: Box<HirExpr>,
        idx: Box<HirExpr>,
    },
    Deref(Box<HirExpr>),
    /// Sema emitted a diagnostic; this lvalue is invalid and must not
    /// reach codegen. Analogous to `HirExprKind::Error` (C-06).
    Error,
}

/// One arm of a `match` expression. The `pattern` field uses
/// [`crate::pattern::HirPattern`] — the AST pattern is already
/// lowered to HIR by `axle_sema::hir_builder::expr::match_expr`
/// so codegen never touches `axle_ast::Pattern`.
#[derive(Debug, Clone)]
pub struct HirMatchArm {
    pub pattern: crate::pattern::HirPattern,
    pub guard: Option<HirExpr>,
    pub body: HirExpr,
    pub span: Span,
}

/// Kind of pre/post increment or decrement.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IncDecOp {
    PreInc,
    PreDec,
    PostInc,
    PostDec,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ids::HirNodeId;

    #[test]
    fn construct_int_literal() {
        let e = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::I32,
            HirExprKind::IntLiteral(42),
        );
        assert!(matches!(e.kind, HirExprKind::IntLiteral(42)));
        assert_eq!(e.ty, HirType::I32);
    }

    #[test]
    fn construct_error_placeholder() {
        let e = HirExpr::error(HirNodeId::new(1), Span::dummy(), HirType::Unit);
        assert!(matches!(e.kind, HirExprKind::Error));
    }

    #[test]
    fn call_target_variants() {
        let _ = HirCallTarget::Function(FunctionId::new(0));
        let _ = HirCallTarget::Method {
            class: TypeId::new(1),
            method: MethodId::new(2),
        };
        let _ = HirCallTarget::Builtin(BuiltinId::new(3));
        let _ = HirCallTarget::Constructor(TypeId::new(4));
        let _ = HirCallTarget::Lambda(LocalId::new(5));
        let _ = HirCallTarget::Import(ImportId::new(6));
    }

    #[test]
    fn lvalue_local_roundtrip() {
        let lv = HirLValue::Local(LocalId::new(3));
        if let HirLValue::Local(id) = lv {
            assert_eq!(id, LocalId::new(3));
        } else {
            panic!("expected Local");
        }
    }
}
