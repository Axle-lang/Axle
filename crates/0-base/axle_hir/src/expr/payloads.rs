//! Payload structs and small enums carried by `HirExprKind`
//! variants. Each struct names the operator family or shape
//! (`HirArithBinary`, `HirIndexExpr`, `HirMatchArm`, …) and keeps
//! the discriminant enum thin — `HirExprKind::ArithBinary(payload)`
//! boxes only the payload pointer.

/// `sizeof<T>()` / `offsetof(T, field)` — one payload for both, because
/// they are one question asked with and without a field.
///
/// `field` is a **declaration** index, the same one `HirFieldExpr.index`
/// carries. Codegen translates it to the physical slot through
/// `phys_field_index` like every other field access, so a measurement and
/// a read of the same field can never disagree about where it went.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct HirLayoutQuery {
    /// The type being measured.
    pub ty: HirType,
    /// `None` asks for the type's size; `Some(i)` asks for the byte
    /// offset of the field declared at index `i`.
    pub field: Option<u32>,
}

use axle_diagnostics::Span;

use super::call_target::HirLValue;
use super::{call_target, signedness, AccessBytes, HirExpr, HirExprKind};
use crate::expr::HirReallocSource;
use crate::ids::{ArenaId, FunctionId, TypeId};
use crate::naming;
use crate::ops::{ArithOp, BitOp, CastKind, CmpOp, LogicOp, UnaryOp};
use crate::pattern::HirPattern;
use crate::program::{AsyncDropKind, HirAllocStrategy, MallocRuntimeCheck};
use crate::stamp::Stamped;
use crate::stmt::{ArrayElementCleanup, SlotOwnership};
use crate::ty::HirType;
use crate::verdict::{AllocEscape, ArithExactness, CtorDisposition, DivFacts, FrameConfinement};

/// One segment of an [`super::HirExprKind::ArrayConcat`]: either a single
/// plain element, or a spread whose source array's elements are all copied
/// in. The element type of every segment matches the concat result's
/// element type (checked by sema before this node is built).
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub enum HirArraySegment {
    /// A single element `v`, contributing exactly one slot. `v.ty` is the
    /// array element type (numeric widening already applied by sema).
    One(HirExpr),
    /// A spread source `s : T[]` (Static or Dynamic), contributing all of
    /// its elements. Codegen reads its runtime length and copies each slot.
    Spread(HirExpr),
}

impl HirArraySegment {
    /// The inner expression carried by the segment — a plain element or a
    /// spread source. Both variants carry one `HirExpr`; walkers descend
    /// through this accessor instead of re-matching the two arms.
    pub fn inner(&self) -> &HirExpr {
        match self {
            HirArraySegment::One(e) | HirArraySegment::Spread(e) => e,
        }
    }

    /// Mutable mirror of [`Self::inner`].
    pub fn inner_mut(&mut self) -> &mut HirExpr {
        match self {
            HirArraySegment::One(e) | HirArraySegment::Spread(e) => e,
        }
    }
}

/// Field-initialiser for a struct literal.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct HirFieldInit {
    pub index: u32,
    pub value: HirExpr,
    pub span: Span,
}

/// Payload shared by `HeapAlloc`, `StackAlloc`, `SharedAlloc` — the
/// allocation kind is discriminated by the enclosing `HirExprKind`
/// variant.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct HirAllocation {
    pub ty: TypeId,
    pub args: Vec<HirExpr>,
    /// Routing strategy finalised by
    /// `axle_sema::hir_analyses::alloc_routing`. Codegen
    /// dispatches on the variant; the default
    /// [`HirAllocStrategy::LibcMalloc`] is overridden by sema for
    /// every reachable allocation site.
    pub strategy: HirAllocStrategy,
    /// Whether this site still owes a constructor call, or had the
    /// constructor's body spliced into it — see [`crate::CtorDisposition`].
    ///
    /// A node field rather than a program-level set of allocation node ids,
    /// because the set does not survive a clone: inlining and generic
    /// instantiation renumber the nodes they copy, so a spliced site's clone
    /// either loses its entry (and invokes the constructor a second time, over
    /// an object the splice already built) or inherits an entry minted for
    /// another node (and skips a constructor that never ran).
    ///
    /// Not persisted: the splice is performed per compilation, and a serialised
    /// body carries the shape without the rewrite. A fresh compilation starts at
    /// [`crate::CtorDisposition::Invoked`], which constructs every object
    /// exactly once.
    #[serde(skip)]
    pub ctor: CtorDisposition,
    /// Whether the value allocated here outlives the scope that made it —
    /// stamped by `axle_sema::hir_passes::escape`'s mandatory analysis, read by
    /// its optional promotion and by `drop_insertion`.
    ///
    /// A node field for the same reason `ctor` is one: a spliced or instantiated
    /// clone carries its own answer. Not persisted — the analysis runs per
    /// compilation, and a serialised body carries the shape without the verdict.
    /// See [`crate::verdict::AllocEscape`] for which way its default runs.
    #[serde(skip)]
    pub escape: AllocEscape,
    /// The cleanups the frame's unwind edge must replay when this allocation's
    /// constructor throws — see [`super::UnwindEdge`]. An allocation is a
    /// raising site because the constructor it invokes is an ordinary call.
    ///
    /// Not persisted: the list names the owned locals of one frame in one
    /// build, and a serialised body is re-lowered into a compilation that never
    /// saw them. A fresh build starts unstamped, which replays nothing.
    #[serde(skip)]
    pub unwind: super::UnwindEdge,
    /// The constructor this site runs, resolved by sema against the class's
    /// overload set (arity, then argument types).
    ///
    /// A class may declare several constructors; which one a `new C(…)` runs is
    /// decided once during lowering, and codegen calls the resolved
    /// [`FunctionId`] rather than re-selecting by class — a class with two
    /// constructors would otherwise always call whichever the index happened to
    /// name first, with the wrong arguments. `None` is the class that declares
    /// none of its own: codegen falls back to the nearest ancestor's, the walk
    /// it has always done.
    ///
    /// Not persisted, and the schema is untouched by it: the value is a
    /// **resolution** of this site, and the reader that wants it is the pass
    /// that runs in this compilation. A body carried in the stdlib metadata
    /// arrives with `None` and stays `None` — its construction sites are
    /// re-lowered where they are instantiated, not decoded.
    #[serde(skip)]
    pub ctor_fid: Option<FunctionId>,
}

impl HirAllocation {
    /// Stamp the resolved constructor, or remap it when the instantiation
    /// rewrite moves the function table. A named door (CONV-040): the lowering
    /// stamps it at construction and `type_id_rewrite` remaps it through here,
    /// so `git grep set_ctor_fid` names every writer.
    pub fn set_ctor_fid(&mut self, ctor: Option<FunctionId>) {
        self.ctor_fid = ctor;
    }
}

/// Payload for `ArenaAlloc` — like `HirAllocation` plus the arena
/// id the object is pinned to.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct HirArenaAllocation {
    pub ty: TypeId,
    pub args: Vec<HirExpr>,
    pub arena: ArenaId,
    /// Always [`HirAllocStrategy::ArenaBump`]. The field exists so
    /// codegen reads every allocation variant the same way.
    pub strategy: HirAllocStrategy,
    /// The cleanups the frame's unwind edge must replay when this allocation's
    /// constructor throws — see [`super::UnwindEdge`]. Same contract as
    /// [`HirAllocation::unwind`]: the arena tier changes where the object
    /// lives, not whether its constructor can raise.
    ///
    /// Not persisted, for the same reason.
    #[serde(skip)]
    pub unwind: super::UnwindEdge,

    /// The constructor this site runs, carried over from the `HeapAlloc` the
    /// escape promotion rewrote — same fact, same resolution, and the same
    /// reason it lives on the node rather than being re-derived in codegen
    /// (CONV-001). `None` for a class that declares no constructor of its own.
    ///
    /// Not persisted: a resolution, recomputed every compilation, not a datum
    /// of the blob. The schema is untouched.
    #[serde(skip)]
    pub ctor_fid: Option<FunctionId>,

    /// The destructor this object registers with the arena, when tearing it
    /// down does anything.
    ///
    /// `None` is the common case and the arena's reason to exist: a plain-data
    /// object is reclaimed by the rewind and registers nothing, so the reclaim
    /// stays O(chunks). `Some(f)` makes codegen emit one
    /// `axle_arena_push_finalizer(obj, f)` after the constructor, and the
    /// scope's rewind runs it before recycling the chunk.
    ///
    /// Stamped by `hir_passes::escape::arena` at the moment it decides the
    /// tier, because that is where both halves of the question are in hand:
    /// whether this allocation may live in the arena, and whether its class's
    /// [`Finalization`](crate::Finalization) leaves anything to run. Codegen
    /// reads the field and resolves no registry of its own (CONV-001).
    #[serde(skip)]
    pub finalizer: Option<FunctionId>,
}

impl HirArenaAllocation {
    /// Remap the resolved constructor when the instantiation rewrite moves the
    /// function table — the same door as [`HirAllocation::set_ctor_fid`], on
    /// the node the escape promotion rebuilds a `HeapAlloc` into. A named door
    /// (CONV-040).
    pub fn set_ctor_fid(&mut self, ctor: Option<FunctionId>) {
        self.ctor_fid = ctor;
    }
}

/// Eager arithmetic binary operator payload.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct HirArithBinary {
    pub op: ArithOp,
    pub lhs: Box<HirExpr>,
    pub rhs: Box<HirExpr>,
    /// Unified type the two operands must be coerced to before the
    /// operation. Computed by sema (using
    /// `axle_sema::assignability::promote_numeric`) at lowering time;
    /// codegen reads the field instead of re-running the promotion
    /// rule. Defaults to `Unit` when sema couldn't promote — codegen
    /// then falls back to `lhs.ty`.
    pub unified_ty: HirType,
    /// Signedness witness for the integer `sdiv`/`udiv`, `srem`/`urem`
    /// selection, stamped by sema's `hir_analyses::scalar_signedness`
    /// from [`Self::unified_ty`] and read by codegen's `ops::arith`.
    /// Defaults to `Signed` (`#[serde(default)]` keeps pre-field
    /// `stdlib_meta.bin` blobs deserialisable), the witness every current
    /// scalar carries.
    #[serde(default)]
    pub signedness: signedness::ScalarSignedness,
    /// What must be emitted around an integer `Div` / `Mod`, and what the
    /// interval analysis proved about each operand — see [`crate::DivFacts`].
    /// Inert for every other [`ArithOp`].
    ///
    /// Grouped on the node rather than held in program-level node-id sets: a
    /// side table loses its entries when a subtree is cloned and renumbered,
    /// and a division whose guard is dropped on the strength of a transplanted
    /// entry is undefined behaviour with no diagnostic.
    ///
    /// Not persisted, matching the sets it supersedes: the proof is rebuilt
    /// every compilation, and the default keeps every guard.
    ///
    /// Boxed and absent by default: only `Div` and `Mod` ever carry it, while
    /// this payload sits on every `+`, `-` and `*` in the program. `None` and
    /// "every guard kept, nothing proved" are the same statement, so the
    /// overwhelmingly common case costs a pointer and no allocation.
    #[serde(skip)]
    pub div: Option<Box<DivFacts>>,
    /// What is proven about this operation's overflow — see
    /// [`ArithExactness`]. Not persisted: the claim is made against one
    /// body's hoisted precheck.
    #[serde(skip)]
    pub exactness: ArithExactness,
}

impl HirArithBinary {
    /// The division plan for this operation — the all-conservative default for
    /// an operation no pass stamped, which is every non-`Div`/`Mod` node.
    pub fn div_facts(&self) -> DivFacts {
        self.div.as_deref().copied().unwrap_or_default()
    }

    /// The division plan, allocating the conservative default on first write.
    /// The only way a pass stamps a division.
    pub fn div_mut(&mut self) -> &mut DivFacts {
        self.div.get_or_insert_with(Box::default)
    }
}

/// Comparison binary operator payload.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct HirCmpBinary {
    pub op: CmpOp,
    pub lhs: Box<HirExpr>,
    pub rhs: Box<HirExpr>,
    /// Common operand type for the comparison. See
    /// [`HirArithBinary::unified_ty`].
    pub unified_ty: HirType,
    /// Signedness witness picking the `S*` vs `U*` integer order
    /// predicate. Stamped by sema from [`Self::unified_ty`], read by
    /// codegen's `ops::cmp`. See [`HirArithBinary::signedness`].
    #[serde(default)]
    pub signedness: signedness::ScalarSignedness,
}

/// Short-circuit logical binary operator payload (`&&` / `||`).
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct HirLogicBinary {
    pub op: LogicOp,
    pub lhs: Box<HirExpr>,
    pub rhs: Box<HirExpr>,
}

/// Bit-wise binary operator payload.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct HirBitBinary {
    pub op: BitOp,
    pub lhs: Box<HirExpr>,
    pub rhs: Box<HirExpr>,
    /// Signedness of the shifted / masked value, stamped by sema's
    /// `hir_analyses::scalar_signedness` from the **left** operand's type and
    /// read by codegen's `ops::bit` to pick `ashr` vs `lshr` on `>>` and
    /// `sext` vs `zext` when reconciling the widths of `& | ^`.
    ///
    /// The left operand rather than a promoted join, because a shift does not
    /// promote: `u32 << i64_count` is a `u32`. For `& | ^` the two operands
    /// already agree — a disagreement is E0037 — so the left one answers for
    /// both.
    ///
    /// Without it `>>` picked its instruction from the *operator*: `Shr` meant
    /// `ashr` and `Ushr` meant `lshr`, so `u32(4000000000) >> 1` answered
    /// 4147483648. `#[serde(default)]` keeps a pre-field `stdlib_meta.bin`
    /// deserialisable, and `Signed` is what every such blob meant.
    #[serde(default)]
    pub signedness: signedness::ScalarSignedness,
}

/// Range expression payload — `lo..hi` or `lo..=hi`.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct HirRangeBinary {
    pub inclusive: bool,
    pub lo: Box<HirExpr>,
    pub hi: Box<HirExpr>,
    /// Signedness witness stamped by sema's
    /// `hir_analyses::index_signedness`. Codegen reads this to pick
    /// `ULE`/`ULT` (both ≥ 0) vs `SLE`/`SLT` (mixed). Default
    /// `MixedSigned` so a HIR constructed before the analysis ran
    /// produces correct (if pessimistic) IR. `#[serde(default)]` keeps
    /// pre-field `stdlib_meta.bin` blobs deserialisable, matching the sibling
    /// witnesses on [`HirArithBinary`] / [`HirCmpBinary`] / [`HirCastExpr`].
    #[serde(default)]
    pub signedness: signedness::RangeSignedness,
}

/// Field access payload — `receiver.field` where `index` is the
/// position of the field within the type identified by `origin`.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct HirFieldExpr {
    pub receiver: Box<HirExpr>,
    pub index: u32,
    pub origin: TypeId,
    /// LLVM-attribute summary codegen attaches to the load
    /// instruction that materialises the field's value. Stamped by
    /// sema's `hir_analyses::load_abi_attrs::run` so codegen reads
    /// `load_attrs.nonnull` / `load_attrs.dereferenceable` instead of
    /// consulting `HirType::is_nonnull_pointer` at emit time. The
    /// `noundef` slot is reserved for when the load site carries the
    /// witness that attribute needs.
    pub load_attrs: LoadAbiAttrs,
    /// What the load may claim about the bytes it reads — stamped by
    /// `axle_sema::hir_analyses::access_bytes`.
    #[serde(default)]
    pub bytes: AccessBytes,
}

impl HirFieldExpr {
    /// A field access with real `(receiver, index, origin)` and `load_attrs`
    /// at its `Default` — the shape sema builds before
    /// `hir_analyses::load_abi_attrs::run` stamps the load attributes.
    pub fn new(receiver: Box<HirExpr>, index: u32, origin: TypeId) -> Self {
        Self {
            receiver,
            index,
            origin,
            load_attrs: LoadAbiAttrs::default(),
            bytes: AccessBytes::default(),
        }
    }
}

/// LLVM attribute summary for a memory load that materialises a
/// pointer-typed value. The fields mirror the LLVM `!nonnull` and
/// `!dereferenceable` load metadata.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct LoadAbiAttrs {
    /// The loaded pointer is statically non-null (`HeapOwned` /
    /// `HeapShared` / `HeapWeak` / `Borrow` / `ArenaRef`, never
    /// `Nullable<T>`). Codegen stamps `!nonnull` when set.
    pub nonnull: bool,
    /// When `Some(class)`, the loaded pointer addresses a live,
    /// statically-sized user class — an `own` / `shared` / `borrow` /
    /// `arenaref` field (never `weak`, whose payload may be freed).
    /// Codegen projects the class's `abi_size` off its own layout
    /// oracle and stamps `!dereferenceable(N)`; the *size* stays in
    /// codegen (the authoritative `TargetData`), so sema and codegen
    /// cannot drift on an over-stated `N` (an over-stated N would be a
    /// UB speculative read). `#[serde(default)]` keeps pre-field
    /// `stdlib_meta.bin` blobs loadable.
    #[serde(default)]
    pub dereferenceable: Option<TypeId>,
}

/// Array / pointer index payload — `receiver[idx]`.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct HirIndexExpr {
    pub receiver: Box<HirExpr>,
    pub idx: Box<HirExpr>,
    /// Sema-stamped signedness for the i32→i64 widening codegen
    /// emits before the GEP. Sema's
    /// `hir_analyses::index_signedness` propagates known-nonneg via
    /// the for-of induction set and IntLiteral ≥ 0 leaves.
    pub idx_signedness: signedness::IndexSignedness,
    /// Sema-stamped bounds-guard policy. Default `Checked`; set to
    /// `Elided` by `bounds::check_index_access` when `0 ≤ idx < N`
    /// is provable against the live `BoundsScope` at lowering.
    pub check: signedness::BoundsCheckPolicy,
    /// Where this receiver's element count comes from — see
    /// [`signedness::HirLenSource`]. Stamped alongside `check`, from the same
    /// receiver match, because that is the last point the receiver's type still
    /// distinguishes a static array from a dynamic one.
    #[serde(default)]
    pub len_source: signedness::HirLenSource,
    /// What the load may claim about the bytes it reads — stamped by
    /// `axle_sema::hir_analyses::access_bytes`.
    #[serde(default)]
    pub bytes: AccessBytes,
}

/// `receiver.length` payload — the element count of an array place.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct HirArrayLen {
    pub receiver: Box<HirExpr>,
    /// Where the count is read from — see [`signedness::HirLenSource`]. Stamped
    /// at lowering from the receiver's type, for the same reason the sibling
    /// stamp on [`HirIndexExpr`] is: that is the last point the type still
    /// distinguishes a static array from a dynamic one, and codegen must not
    /// re-derive it (CONV-001).
    #[serde(default)]
    pub len_source: signedness::HirLenSource,
}

/// `lhs ?? rhs` payload. Lowered by codegen with single evaluation
/// of `lhs` (the result feeds both the null check and the
/// non-null path).
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct HirNullCoalesce {
    pub lhs: Box<HirExpr>,
    pub rhs: Box<HirExpr>,
    /// Sema-stamped: when `true`, `rhs` is provably side-effect-free and
    /// non-trapping, so codegen emits a branchless `select present, lhs,
    /// rhs` instead of a `cond-br` + phi diamond. Stamped by
    /// `hir_passes::peephole`; codegen reads it, never re-derives it
    /// (CONV-001). `#[serde(default)]` keeps prebuilt stdlib metadata
    /// blobs (written before the field existed) loadable.
    #[serde(default)]
    pub branchless: bool,
}

/// Payload of a `Ternary` expression — a condition plus two equal-typed
/// branches. An `if` in value position lowers to `Ternary`, so this is
/// the single carrier of every conditional value.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct HirConditional {
    pub cond: Box<HirExpr>,
    pub then_expr: Box<HirExpr>,
    pub else_expr: Box<HirExpr>,
}

/// `match scrutinee { arms… }` payload.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct HirMatch {
    pub scrutinee: Box<HirExpr>,
    pub arms: Vec<HirMatchArm>,
}

/// `match type <scrutinee> { Pattern => body, … }` payload — a
/// compile-time type switch. Resolved entirely by sema and **never**
/// reaches codegen: where the scrutinee is concrete it folds to the
/// chosen arm at lowering; in a generic body it survives as this node
/// until instantiation, where `BodySubstituter` substitutes
/// `scrutinee_ty`, selects the matching arm, and replaces the node with
/// that arm's body.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct HirMatchType {
    pub scrutinee_ty: HirType,
    pub arms: Vec<HirMatchTypeArm>,
}

/// One arm of a [`HirMatchType`]. When `unsupported` is `Some(msg)` the
/// arm is an `unsupported "msg"` branch: selecting it (concretely or at a
/// generic instantiation) is a compile-time rejection carrying `msg`, and
/// `body` is an `HirExprKind::Error` placeholder.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct HirMatchTypeArm {
    pub pattern: HirMatchTypePattern,
    pub body: HirExpr,
    /// `Some(msg)` ⇔ this is an `unsupported "msg"` arm. `#[serde(default)]`
    /// keeps older `stdlib_meta.bin` blobs (which predate the field)
    /// deserialisable.
    #[serde(default)]
    pub unsupported: Option<String>,
}

/// Left side of a `match type` arm.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub enum HirMatchTypePattern {
    /// Exact type — matches when the (substituted) scrutinee equals it.
    Exact(HirType),
    /// A `|`-separated alternation (`i8 | i16 | i32`), two or more types.
    AnyOf(Vec<HirType>),
    /// `_` — the catch-all.
    Wildcard,
}

/// Call payload. `target` is already resolved by sema; codegen does
/// no additional name lookup.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct HirCallExpr {
    pub target: call_target::HirCallTarget,
    pub args: Vec<HirExpr>,
    /// Span of just the callee identifier (e.g. `print` in
    /// `print("hi")`, `m` in `obj.m(x)`, `Foo` in `new Foo()`). Used
    /// by the LSP semantic-tokens handler so colouring stops at the
    /// identifier rather than spilling onto the parens / args.
    ///
    /// For sema-synthesised calls (refcount inc/dec, ctor / dtor
    /// inserts), this falls back to the enclosing expression span.
    pub callee_span: axle_diagnostics::Span,
    /// Per-call-site facts stamped by sema's `hir_analyses::call_effects`
    /// and read by codegen at the call site (e.g. the LLVM `tail`
    /// qualifier). Defaults pessimistic until the analysis runs.
    pub effect: super::CallEffect,
}

/// Struct literal payload — `StructName { field: value, … }`.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct HirStructInit {
    pub ty: TypeId,
    pub fields: Vec<HirFieldInit>,
    /// Span of just the type identifier (`StructName`). Used by the
    /// LSP semantic-tokens handler to colour only the type name.
    pub name_span: axle_diagnostics::Span,
}

/// Assignment payload — `target = value`.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct HirAssignExpr {
    pub target: HirLValue,
    pub value: Box<HirExpr>,
}

/// Compound assignment payload — `target <op>= value`.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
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
/// families. A separate `Assign(BitBinary(target_read, rhs))`
/// desugaring would re-evaluate any side effects in the target's
/// index / field path twice; the unified variant evaluates the
/// lvalue once.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum CompoundOp {
    Arith(ArithOp),
    Bit(BitOp),
}

/// Increment / decrement payload — `x++`, `x--`, `++x`, `--x`.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct HirIncDecExpr {
    pub target: HirLValue,
    pub op: IncDecOp,
}

/// Unary operator payload — `-x`, `!x`, `~x`.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct HirUnaryExpr {
    pub op: UnaryOp,
    pub operand: Box<HirExpr>,
}

/// `malloc<T>(count)` — typed array allocation payload.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct HirMallocArray {
    pub elem: HirType,
    pub count: Box<HirExpr>,
    /// Routing strategy finalised by
    /// `axle_sema::hir_analyses::alloc_routing::strategy::decide_malloc_array`.
    pub strategy: HirAllocStrategy,
    /// Whether codegen must emit a runtime guard on `count`. Sema
    /// downgrades to [`MallocRuntimeCheck::None`] when `count` is
    /// provably positive.
    pub runtime_check: MallocRuntimeCheck,
    /// Whether codegen must zero the data region after allocation. Stamped
    /// `true` by `alloc_routing` when the element type carries a per-element
    /// teardown (`ArrayElementCleanup::classify(elem) != None` — a
    /// `Shared<U>` slot or an owned class with a destructor). `malloc` leaves
    /// data uninitialised by contract and the header writes `length = count`,
    /// so the scope-exit `FreeArray`/`DropArray` per-element walk would
    /// `RefcountDec` / `dtor` a garbage pointer in any slot never written
    /// (e.g. an `ArrayList` capacity beyond its length). Zeroing makes an
    /// unwritten slot null, so that per-element teardown is a null-safe
    /// no-op. POD-element arrays stay `false` (no per-element walk, no cost).
    #[serde(default)]
    pub zero_data: bool,
    /// The buffer this allocation **supersedes**, when the surrounding
    /// malloc / copy / free is one `realloc` written out — see
    /// [`crate::HirReallocSource`]. Stamped by
    /// `axle_sema::hir_passes::idioms::realloc_idiom`, which also deletes the copy and
    /// the free it subsumes, so a consumer that ignores this field would emit an
    /// allocation whose contents are never carried over.
    ///
    /// Defaults to `None`, the conservative value: an unrecognised shape stays
    /// four independent statements and behaves exactly as before.
    ///
    /// **Never serialised**, and the recogniser is barred from the stdlib build
    /// because of it. The payload holds node ids from the body it was recognised
    /// in, and a generic stdlib method is monomorphised per user compile — a
    /// carried stamp would name a numbering that no longer exists.
    ///
    /// Unlike [`crate::HirFunction::accessor`], which is also skipped, this stamp
    /// cannot simply be re-derived: recognising it **deletes** the copy and the
    /// free, so a serialised body that had been rewritten would arrive with the
    /// shape consumed and the stamp gone — an allocation nothing fills. The two
    /// halves travel together or not at all, which is why
    /// `axle_sema::hir_passes::idioms::realloc_idiom` returns early on
    /// `HirProgram::is_stdlib_build`.
    #[serde(skip)]
    pub supersedes: Option<Box<HirReallocSource>>,
    /// Whether the buffer is reachable only from the frame that allocates it —
    /// see [`FrameConfinement`]. Written through [`Self::set_confinement`] by
    /// `axle_sema::hir_passes::escape`, read by `hir_analyses::alloc_routing`'s
    /// one classifier, which both the allocation tier and the scope-exit release
    /// consult.
    ///
    /// Persisted, unlike the node-id-bearing stamps beside it: a generic body
    /// carried in the stdlib metadata already holds the release decided against
    /// this verdict, so a decoded default would put the buffer back on the heap
    /// with its release withheld. The default, [`FrameConfinement::Escapes`],
    /// keeps the heap tier.
    #[serde(default)]
    pub confinement: FrameConfinement,
}

/// `expr as T` — type cast payload.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct HirCastExpr {
    pub expr: Box<HirExpr>,
    pub to: HirType,
    pub kind: CastKind,
    /// Whether a narrowing keeps its operand's value — stamped by sema's
    /// `hir_analyses::range` from the operand's proven interval and read by
    /// codegen's `expr::casts` to emit the truncation with `nsw`.
    ///
    /// The fact is not about the cast, it is about the **round trip**: an API
    /// narrower than its callers' values produces `x as i32 as i64`, and the
    /// pair is the identity on `x` exactly when this witness holds. Sema's
    /// `narrowing_roundtrip` rewrites it that way, since LLVM does not fold
    /// `sext (trunc nsw x)` from the flag. Defaults to [`NarrowingFit::Unknown`]
    /// (`#[serde(default)]` keeps pre-field `stdlib_meta.bin` blobs
    /// deserialisable), which emits
    /// the plain truncation every cast carried before the stamp existed.
    ///
    /// It carries its provenance because two passes prove it from **different
    /// premises**, and one of them must not overwrite the other. `range` proves
    /// a *value* premise (the operand's interval fits the target window) and
    /// rewrites its verdict every round, negative answers included. A width
    /// premise — a length, or a value the relational engine bounded by one —
    /// is invisible to an interval domain, which routes every memory read to ⊤;
    /// its silence is ignorance, not a counter-example. See
    /// [`crate::stamp::Stamped`] and `range::carry::narrowing_fit` for the
    /// resulting who-wins rule.
    #[serde(default)]
    pub narrowing_fit: Stamped<signedness::NarrowingFit>,
    /// Which signed/unsigned instruction this cast lowers to — `sext` vs
    /// `zext` on an `IntWidening`, `sitofp` vs `uitofp` on an `IntToFloat`,
    /// `fptosi` vs `fptoui` on a `FloatToInt`.
    ///
    /// Stamped by sema's `hir_analyses::scalar_signedness` from whichever end
    /// of the conversion is the integer one: the **source** for the first two,
    /// the **target** for `FloatToInt`. It names the instruction rather than an
    /// operand, because on a float→int cast the source has no signedness to
    /// read and the answer is still needed. Defaults to `Signed`. See
    /// [`HirArithBinary::signedness`].
    #[serde(default)]
    pub signedness: signedness::ScalarSignedness,
}

impl HirCastExpr {
    /// Stamp [`Self::narrowing_fit`] — the fact's one write door (CONV-040).
    ///
    /// Two passes conclude it from premises that cannot see each other, so
    /// `git grep set_narrowing_fit` is what states both writers:
    /// `range::carry::narrowing_fit` proves a *value* premise and rewrites its
    /// verdict every round, positive and negative; the relational
    /// `dataflow::width_stamp` proves a *width* premise the interval domain
    /// cannot see and refines without ever clearing. The who-wins rule that keeps
    /// the two apart reads the stamp's provenance at each write site, not here —
    /// this door replaces the write, not the protocol.
    pub fn set_narrowing_fit(&mut self, narrowing_fit: Stamped<signedness::NarrowingFit>) {
        self.narrowing_fit = narrowing_fit;
    }
}

/// `expr is T` — runtime type check payload.
///
/// Only the positive form is a node: the parser desugars `expr !is T`
/// to `Unary(LogicalNot, TypeCheck(expr, T))`, so a negation is the
/// logical-not of a positive check, never a distinct shape here.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct HirTypeCheck {
    pub expr: Box<HirExpr>,
    pub against: TypeId,
}

/// Which runtime a launch reaches. Total, so a codegen reader is an
/// exhaustive `match` and a third runtime breaks compilation until it is
/// handled (CONV-003).
///
/// It rides **on the node** (a field of [`HirSpawn`]), never in an
/// `HirNodeId`-keyed side table: `inline_trivial` and generic instantiation
/// renumber what they copy, and a lost entry would read as "this launch is a
/// task" on a launch that should have been an OS thread — a silent loss of
/// parallelism, which compiles and runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub enum SpawnRuntime {
    /// `spawn f(args)` — a stackful task on a pooled stack (`axle_task_spawn`).
    #[default]
    Task,
    /// `Thread::run(f, args…)` — an OS thread the runtime creates
    /// (`axle_thread_spawn`).
    OsThread,
    /// `Thread::create(f, args…)` — an OS thread the runtime prepares and does
    /// not start (`axle_thread_create`); the handle's `run()` starts it.
    OsThreadCreated,
}

impl SpawnRuntime {
    /// The verb the source writes for this backing, for a diagnostic or a HIR
    /// dump: the backings share one node and one handle type, so the spelling
    /// is all that tells a reader which door the program went through.
    ///
    /// Every arm is composed from [`crate::naming`], one home per spelling, so
    /// a surface rename cannot leave the diagnostic behind.
    pub fn verb(self) -> String {
        match self {
            SpawnRuntime::Task => naming::SPAWN_KEYWORD.to_string(),
            SpawnRuntime::OsThread => {
                naming::qualified_method_key(naming::THREAD_TYPE_NAME, naming::THREAD_RUN_METHOD)
            }
            SpawnRuntime::OsThreadCreated => {
                naming::qualified_method_key(naming::THREAD_TYPE_NAME, naming::THREAD_CREATE_METHOD)
            }
        }
    }
}

/// What becomes of the value a launched call returns.
///
/// A `Future<T>` hands its `T` to the `await` that consumes it, so the worker
/// widens the value into the handle's `i64` slot. A `Thread` hands nothing on —
/// `join()` yields `void` — so a value widened there would be a value no one
/// ever narrows, and an owned one would leak. The fate is stated here rather
/// than read off [`SpawnRuntime`] by codegen, because what a discarded value
/// needs released is a reading of its type only sema may make (CONV-001).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub enum SpawnResult {
    /// Widened into the handle's slot for the consumer to narrow. The only fate
    /// that crosses the slot, so the only one E0729's portability gate reads.
    #[default]
    Handed,
    /// Never consumed: the worker releases it in place, through the kind
    /// [`AsyncDropKind::of_value`] reads off the result type — when the entry
    /// hands its caller ownership of the value. `None` is a value the worker
    /// must leave alone: a scalar, a shape no primitive releases, or a value
    /// the entry may have been handed rather than made (`return p;`), which
    /// its launching frame still releases. Each leaks rather than releases
    /// twice or through the wrong primitive.
    Discarded(Option<AsyncDropKind>),
}

/// How a launch keeps one of its arguments alive for the task's whole run.
///
/// A task outlives the frame that launched it, so an argument the frame
/// releases at its scope exit is a value the task may still be reading. Each
/// argument is co-owned by the task, handed to it, or left with the frame, and
/// which is a reading of ownership only sema may make (CONV-001).
#[derive(Debug, Clone, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub enum ArgHandover {
    /// The worker does nothing with it: a scalar, a value the callee takes over
    /// through an `own` parameter, or one this frame does not own.
    #[default]
    Lent,
    /// A strong `Shared<T>` reference the task co-owns: the worker drops it once
    /// the target returns, the class naming the destructor of the last drop.
    CoOwned {
        class: Option<TypeId>,
        count: CountSource,
    },
    /// An owned value the launching frame gives up at the launch; the worker
    /// releases it once the target returns.
    Transferred(HandedRelease),
    /// A stdlib handle the launching frame stops closing: a registry index any
    /// number of tasks may name, with no count to say when the last one is done.
    /// Left open rather than closed under a task still using it.
    Abandoned,
}

/// Where the task's reference to a co-owned `Shared<T>` argument comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum CountSource {
    /// The frame keeps its own reference, so the launch raises the count once
    /// for the task when it packs the argument.
    Raised,
    /// The argument is a fresh reference nothing else holds (an allocation, a
    /// call result): the task takes that count over and raises none.
    Handed,
}

/// The release a transferred argument is owed once the target returns — the
/// same release the launching frame would have run at its scope exit.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum HandedRelease {
    /// An owned `string`: `axle_string_free`.
    String,
    /// A single heap object: its class destructor, then `libc::free`. The class
    /// is the object's, whether or not it has a destructor.
    Object(Option<TypeId>),
    /// A dynamic `T[]`: the element walk this cleanup names, then the buffer.
    Array(ArrayElementCleanup),
    /// A struct value whose type owns heap fields: its destructor over the
    /// worker's copy, which the frame reclaims.
    Struct(TypeId),
    /// A stdlib handle-class instance — an `i64` registry index, not storage,
    /// so `free` would be handed a number. The release is the class's native
    /// `__release` ([`crate::naming::HANDLE_RELEASE_METHOD`]), the same call
    /// `drop_insertion` stamps at a handle local's scope exit. Carries the
    /// resolved [`FunctionId`] — read off
    /// [`crate::HirProgram::stdlib_handle_teardowns`] by the pass that stamps
    /// it — so codegen needs no second lookup.
    Handle(FunctionId),
}

/// The handover an argument has when no analysis wrote one.
static LENT: ArgHandover = ArgHandover::Lent;

/// `Spawn` payload — the launch of a concurrent unit.
///
/// `call` is the target call (free function, method, or constructor), whose
/// arguments are packed into the argument block the worker unpacks. `runtime`
/// is stamped by `hir_builder` at construction, `result` seeded there and its
/// release refined by a sema analysis that also writes `unclaimed_release`,
/// `handover` written by the escape pass; codegen reads them and re-derives
/// none from the callee's shape (CONV-001).
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct HirSpawn {
    pub call: Box<HirExpr>,
    #[serde(default)]
    pub runtime: SpawnRuntime,
    /// What becomes of the call's value. [`Self::launch`] seeds the fate from
    /// the runtime, so an OS-thread launch never defaults to a slot nothing
    /// reads; the release a discarded value is owed is written through
    /// [`Self::set_result`] by `hir_analyses::thread_result_release`, once
    /// instantiation has settled the result type and the entry's ownership
    /// facts are stamped.
    #[serde(default)]
    pub result: SpawnResult,
    /// How each argument of `call` is kept alive for the task's run, by
    /// argument position; read through [`Self::arg_handover`], which answers
    /// [`ArgHandover::Lent`] past the end. Written through
    /// [`Self::set_handover`] by `hir_passes::escape`'s spawn handover, and read
    /// by `drop_insertion` (which withholds the frame's release of what the
    /// task takes) and by codegen (which raises and releases).
    ///
    /// Not persisted: the escape pass rewrites it on every body of every
    /// compilation, carried ones included, before either reader runs.
    #[serde(skip)]
    pub handover: Vec<ArgHandover>,
    /// How the runtime releases a task's value nobody consumes — a handle a
    /// `.timeout` gave up on, whose task settles later. The kind
    /// [`AsyncDropKind::of_value`] reads off the task's result type, kept only
    /// when the launched target is proven to hand its caller ownership of the
    /// value — the proof [`SpawnResult::Discarded`]'s release is kept under.
    /// `None` for a value with nothing to release, for a target that may
    /// return an alias its real owner releases, and for every OS-thread
    /// launch, whose value never reaches a handle. Written through
    /// [`Self::set_unclaimed_release`] by `hir_analyses::thread_result_release`;
    /// read by codegen, which hands it to the task door.
    ///
    /// Not persisted: the analysis rewrites it on every body of every
    /// compilation before codegen reads it.
    #[serde(skip)]
    pub unclaimed_release: Option<AsyncDropKind>,
    /// The release a `Thread` entry's discarded value is owed when
    /// [`Self::result`]'s [`AsyncDropKind`] cannot name it, kept only for an entry
    /// proven to hand its caller the value, written by
    /// [`Self::set_result_release`] from the escape pass's handover stamp and not
    /// persisted.
    #[serde(skip)]
    pub result_release: Option<HandedRelease>,
    /// The cleanups the frame's unwind edge must replay when the launch is
    /// refused — see [`super::UnwindEdge`]: the task and `Thread::run` doors
    /// raise `IllegalStateException` when the platform cannot give them a
    /// stack, a fault handler or a thread. `Thread::create` raises nothing, so
    /// its edge is never taken.
    ///
    /// Not persisted, for the same reason as [`HirAllocation::unwind`].
    #[serde(skip)]
    pub unwind: super::UnwindEdge,
}

impl HirSpawn {
    /// A `spawn f(args)` — the pooled stackful task.
    ///
    /// Named rather than built field-by-field so a site states *which* launch
    /// it mints instead of restating the default.
    pub fn task(call: Box<HirExpr>) -> Self {
        Self::launch(call, SpawnRuntime::Task)
    }

    /// The one construction, so a launch cannot disagree with another about the
    /// fields it does not name, and the door for a caller whose backing is
    /// computed rather than spelled.
    ///
    /// The result's fate is seeded from the runtime: a task hands its value on,
    /// a thread discards it with nothing released — a leak, never a value
    /// widened into a slot no one narrows. The release is refined later,
    /// through [`Self::set_result`].
    pub fn launch(call: Box<HirExpr>, runtime: SpawnRuntime) -> Self {
        let result = match runtime {
            SpawnRuntime::Task => SpawnResult::Handed,
            SpawnRuntime::OsThread | SpawnRuntime::OsThreadCreated => SpawnResult::Discarded(None),
        };
        Self {
            call,
            runtime,
            result,
            handover: Vec::new(),
            unclaimed_release: None,
            result_release: None,
            unwind: super::UnwindEdge::default(),
        }
    }

    /// Conclude what becomes of the call's value — the one write door of
    /// [`Self::result`] (CONV-040), called by `hir_analyses::thread_result_release`.
    pub fn set_result(&mut self, result: SpawnResult) {
        self.result = result;
    }

    /// Conclude how each argument is kept alive for the task's run — the one
    /// write door of [`Self::handover`] (CONV-040), called by the escape pass.
    pub fn set_handover(&mut self, handover: Vec<ArgHandover>) {
        self.handover = handover;
    }

    /// Conclude how an unconsumed task value is released — the one write door
    /// of [`Self::unclaimed_release`] (CONV-040), called by
    /// `hir_analyses::thread_result_release`.
    pub fn set_unclaimed_release(&mut self, release: Option<AsyncDropKind>) {
        self.unclaimed_release = release;
    }

    /// Conclude how a thread's discarded value is released when its
    /// [`AsyncDropKind`] cannot name the release — the one write door of
    /// [`Self::result_release`] (CONV-040), called by the escape pass's
    /// handover stamp.
    pub fn set_result_release(&mut self, release: Option<HandedRelease>) {
        self.result_release = release;
    }

    /// The handover of argument `index`: [`ArgHandover::Lent`] for a position
    /// no analysis wrote, which is the frame keeping what it passed.
    pub fn arg_handover(&self, index: usize) -> &ArgHandover {
        self.handover.get(index).unwrap_or(&LENT)
    }

    /// The arguments the launch packs, in the positions [`Self::handover`]
    /// indexes: a call's (receiver first for a method), a constructor's, or
    /// the arguments a coroutine creation moved them into. Empty for any other
    /// shape, which sema's launch checks refuse.
    pub fn launch_args(&self) -> &[HirExpr] {
        if let HirExprKind::Call(call) = &self.call.kind {
            return &call.args;
        }
        if let HirExprKind::CoroCreate(create) = &self.call.kind {
            return &create.args;
        }
        self.call.allocation_args().unwrap_or(&[])
    }
}

impl ArgHandover {
    /// `true` when the launching frame no longer releases the argument: the
    /// task releases it, or nothing does.
    pub fn frame_gives_up(&self) -> bool {
        match self {
            ArgHandover::Transferred(_) | ArgHandover::Abandoned => true,
            ArgHandover::Lent | ArgHandover::CoOwned { .. } => false,
        }
    }
}

/// `CoroCreate` payload — the async call site after the
/// async-lowering transform. `resume` is the rewritten async fn
/// (the state machine), `frame_type` its synthesised frame class,
/// `args` the original call arguments, evaluated at the site and
/// moved into the frame's parameter fields.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct HirCoroCreate {
    pub resume: FunctionId,
    pub frame_type: TypeId,
    pub args: Vec<HirExpr>,
}

/// `Async::all(futures)` / the mint half of `await all futures` payload —
/// registers a joined entry (a real `Future<T[]>` handle, fully
/// storable, passable, awaitable later like any other `Future`) without
/// suspending. `futures` is a materialised heap `Future<T>[]` buffer
/// (an `ArrayConcat` single-spread) whose ownership passes to the join's
/// runtime collector.
///
/// `elem_result` is `T`, so the join-resume codegen synthesises narrows each
/// collected child result without re-deriving it from `HirExpr.ty` (CONV-001).
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct HirJoinCreate {
    pub futures: Box<HirExpr>,
    pub elem_result: HirType,
    /// How the join's collector releases a collected `T` it will not hand on
    /// (the join cancelled, or a sibling threw). Stamped by
    /// `hir_analyses::join_release` once no later pass can substitute a type
    /// into `elem_result`; `None` until then, for a `T` with nothing to
    /// release, and for a join whose [`Self::collected`] values are not its
    /// own — a leak on cancel, never a double free.
    #[serde(default)]
    pub elem_drop: Option<AsyncDropKind>,
    /// Whether the values the join collects are its own: `Owned` when every
    /// child is a launch the join's function can see and whose target is
    /// proven to hand its value over, `Borrowed` when any child may resolve to
    /// an alias its holder still releases. Written through
    /// [`Self::set_collected`] by `drop_insertion`, on the natural body where
    /// each child's launch is still a call; read by `join_release`.
    ///
    /// Not persisted: the pass rewrites it on every body it walks, and a body
    /// it does not walk keeps `Borrowed`.
    #[serde(skip)]
    pub collected: SlotOwnership,
}

impl HirJoinCreate {
    /// A join over `futures` whose results are `elem_result`, its release not
    /// yet decided.
    pub fn new(futures: Box<HirExpr>, elem_result: HirType) -> Self {
        Self {
            futures,
            elem_result,
            elem_drop: None,
            collected: SlotOwnership::Borrowed,
        }
    }

    /// The one write door of [`Self::elem_drop`], called by the sema
    /// analysis that decides how the collector releases a discarded result.
    pub fn set_elem_drop(&mut self, elem_drop: Option<AsyncDropKind>) {
        self.elem_drop = elem_drop;
    }

    /// The one write door of [`Self::collected`] (CONV-040), called by
    /// `drop_insertion`, which holds the launch proof.
    pub fn set_collected(&mut self, collected: SlotOwnership) {
        self.collected = collected;
    }
}

/// `future.timeout(ms)` payload — drive the event loop until the future
/// resolves (consume + yield its value) or the deadline hits, in which
/// case the coroutine is cancelled and `TimeoutException` is thrown.
/// Timeout is the coroutine backing's single error channel — caught by
/// the same `try`/`catch` as any other async throw. It reaches
/// `axle_coro_await` only: a stackful entry raises the runtime's
/// `IllegalStateException` shape, like any other wrong-verb call.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct HirAwaitTimeout {
    pub future: Box<HirExpr>,
    pub millis: Box<HirExpr>,
    /// The cleanups the frame's unwind edge must replay when the awaited future
    /// completes exceptionally, or when the deadline throws
    /// `TimeoutException` — see [`super::UnwindEdge`]. Both exits leave the
    /// frame without running the statement list.
    ///
    /// Not persisted: the list names one frame's owned locals in one build.
    #[serde(skip)]
    pub unwind: super::UnwindEdge,
}

/// `await future` payload — also minted by `future.timeout(ms)`'s re-entry.
///
/// Consumes the handle through one door. The node carries **no** static
/// backing choice: both execution backings share the single `Future<T>`
/// handle type, so sema cannot know which one minted the entry. The runtime
/// door decides, reading the entry's own kind (`TaskEntry`), and the single
/// `axle_await` call it lowers to dispatches on that.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct HirAwait {
    pub future: Box<HirExpr>,
    /// The cleanups the frame's unwind edge must replay when the awaited
    /// future completes exceptionally — see [`super::UnwindEdge`].
    /// The exception surfaces at the `await`, not at the call that minted the
    /// future, so this is the site that owns the edge.
    ///
    /// Not persisted: the list names one frame's owned locals in one build.
    #[serde(skip)]
    pub unwind: super::UnwindEdge,
}

/// One arm of a `match` expression. The `pattern` field uses
/// [`crate::pattern::HirPattern`] — the AST pattern is already
/// lowered to HIR by `axle_sema::hir_builder::expr::match_expr`
/// so codegen never touches `axle_ast::Pattern`.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct HirMatchArm {
    pub pattern: HirPattern,
    pub guard: Option<HirExpr>,
    pub body: HirExpr,
    pub span: Span,
}

/// Kind of pre/post increment or decrement.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum IncDecOp {
    PreInc,
    PreDec,
    PostInc,
    PostDec,
}

/// `Shared::try_unwrap(s)` — the speculative payload recovery.
///
/// The decrement it performs is a real refcount decrement, so it owes the same
/// question every `RefcountDec` owes: does this pointer need its null guard.
/// The answer is not the operand's type alone — a value read out of a
/// container holds a null a non-nullable element type denies, because the slot
/// was zeroed before the program wrote it — so it reads the operand's
/// **shape**, which is a fact sema states and codegen may not re-derive
/// (CONV-001). Stamped where the node is built, read at the emit site.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct HirTryUnwrap {
    /// The `Shared<T>` handle whose payload is being recovered.
    pub inner: Box<HirExpr>,
    /// Whether the decrement keeps its null guard.
    #[serde(default)]
    pub nullability: crate::PointerNullability,
}

#[cfg(test)]
mod unwind_carrier_tests {
    use super::*;
    use crate::expr::HirExprKind;
    use crate::ids::{ArenaId, HirNodeId};
    use crate::stmt::{HirStmt, HirStmtKind};

    fn a_cleanup() -> HirStmt {
        HirStmt::new(HirStmtKind::Break, Span::dummy())
    }

    fn an_expr() -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::Unit,
            HirExprKind::IntLiteral(0),
        )
    }

    fn an_allocation() -> HirAllocation {
        HirAllocation {
            ty: TypeId::new(1),
            args: Vec::new(),
            strategy: HirAllocStrategy::default(),
            ctor: Default::default(),
            unwind: Default::default(),
            escape: Default::default(),
            ctor_fid: None,
        }
    }

    #[test]
    fn test_raising_payload_defaults_replay_no_cleanup() {
        // The conservative direction on every carrier: a leak on the throwing path,
        // never a second release of a binding the normal path already dropped.
        let arena = HirArenaAllocation {
            ty: TypeId::new(1),
            args: Vec::new(),
            arena: ArenaId::new(0),
            strategy: HirAllocStrategy::ArenaBump,
            unwind: Default::default(),
            finalizer: None,
            ctor_fid: None,
        };
        let await_expr = HirAwait {
            future: Box::new(an_expr()),
            unwind: Default::default(),
        };
        let timeout = HirAwaitTimeout {
            future: Box::new(an_expr()),
            millis: Box::new(an_expr()),
            unwind: Default::default(),
        };
        assert!(an_allocation().unwind.is_empty());
        assert!(arena.unwind.is_empty());
        assert!(await_expr.unwind.is_empty());
        assert!(timeout.unwind.is_empty());
        assert!(HirSpawn::task(Box::new(an_expr())).unwind.is_empty());
    }

    #[test]
    fn test_unwind_cleanups_travel_with_a_cloned_node() {
        // Inlining and instantiation renumber what they clone, so a
        // `HirNodeId`-keyed table would orphan the entry; a field travels.
        let mut alloc = an_allocation();
        alloc
            .unwind
            .set(vec![a_cleanup()], crate::CleanupSetId::UNSHAREABLE);
        let clone = alloc.clone();
        assert_eq!(clone.unwind.cleanups().len(), 1);
    }

    #[test]
    fn test_unwind_cleanups_are_not_carried_across_a_serialisation() {
        // The mirror property: the list names one frame's owned locals in one
        // build, so a body re-lowered into another compilation must start at
        // the conservative default rather than replay a stranger's bindings.
        let mut alloc = an_allocation();
        alloc
            .unwind
            .set(vec![a_cleanup()], crate::CleanupSetId::UNSHAREABLE);

        let cfg = bincode::config::standard();
        let bytes = bincode::serde::encode_to_vec(&alloc, cfg).expect("encode");
        let (back, _): (HirAllocation, usize) =
            bincode::serde::decode_from_slice(&bytes, cfg).expect("decode");

        assert_eq!(back.ty, TypeId::new(1));
        assert!(back.unwind.is_empty());
    }
}

#[cfg(test)]
mod spawn_result_tests {
    use super::*;
    use crate::expr::HirExprKind;
    use crate::ids::HirNodeId;

    fn a_call() -> Box<HirExpr> {
        Box::new(HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::Unit,
            HirExprKind::IntLiteral(0),
        ))
    }

    /// A task hands its value on; a thread has no consumer, so its launch starts
    /// out discarding with nothing released — a leak until sema names the
    /// release, never a value widened into a slot no one narrows.
    #[test]
    fn test_launch_seeds_the_result_fate_from_the_runtime() {
        assert_eq!(HirSpawn::task(a_call()).result, SpawnResult::Handed);
        for runtime in [SpawnRuntime::OsThread, SpawnRuntime::OsThreadCreated] {
            assert_eq!(
                HirSpawn::launch(a_call(), runtime).result,
                SpawnResult::Discarded(None),
                "{runtime:?} has no consumer for its value"
            );
        }
    }

    /// The release sema names travels with the node through a serialisation, so a
    /// launch in a body carried across compilations keeps it.
    #[test]
    fn test_set_result_is_carried_across_a_serialisation() {
        let mut spawn = HirSpawn::launch(a_call(), SpawnRuntime::OsThread);
        let release = SpawnResult::Discarded(Some(AsyncDropKind::String));
        spawn.set_result(release);

        let cfg = bincode::config::standard();
        let bytes = bincode::serde::encode_to_vec(&spawn, cfg).expect("encode");
        let (back, _): (HirSpawn, usize) =
            bincode::serde::decode_from_slice(&bytes, cfg).expect("decode");

        assert_eq!(back.result, release);
        assert_eq!(back.runtime, SpawnRuntime::OsThread);
    }
}
