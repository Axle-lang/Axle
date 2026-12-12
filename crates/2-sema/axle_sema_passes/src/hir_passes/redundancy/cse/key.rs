//! CSE structural fingerprints and their memoised construction.
//!
//! [`Key`] is the id/position-independent fingerprint of a CSE-eligible
//! pure-arithmetic subtree. [`KeyScope::key_of`] pairs the structural key with a
//! *position-sensitive* write gate ([`key_reads_written`]): the structure
//! is memoised by **node identity** — the widened carrier descent would
//! otherwise rebuild each key — while availability is re-checked per
//! statement position against the [`BlockWrites`] visible there.
//!
//! The memo keys on the node's heap **address**, never its `HirNodeId`.
//! `HirNodeId::new(0)` is the placeholder every synthesised / default node
//! carries, so a great many *structurally different* live nodes share it —
//! keying the memo on the id would serve one node's key for another and
//! silently miscompile (a false CSE merge). A node's address, by contrast,
//! is unique among the live nodes the cache spans, so a cache hit is always
//! the exact same node. Two *structurally identical* nodes at different
//! addresses are keyed independently and merge only through `Key` equality
//! — operand order and all — so no correctness guard is weakened.

use std::collections::HashMap;
use std::ptr;

use axle_hir_core::ids::{LocalId, ParamId};
use axle_hir_core::ops::{ArithOp, BitOp, CmpOp, UnaryOp};
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::{ArithOverflow, PlainOverflow};

use axle_hir::expr::{HirArithBinary, HirExpr, HirExprKind};

use super::writes::BlockWrites;

/// Structural fingerprint of a CSE-eligible subexpression. Excludes node
/// id and span (two source occurrences differ there but must compare
/// equal); floats are keyed by bit pattern so `+0.0` / `-0.0` / `NaN`
/// never wrongly merge.
///
/// A numeric literal leaf additionally carries a width tag ([`width_tag`]).
/// A `Local` / `Param` leaf pins its own type (a given binding has one),
/// and an arithmetic tree is width-homogeneous, so the only way two
/// structurally-identical trees can differ in result width is a literal
/// evaluated at a different width — `100000 * 100000` as `i64` vs `i32`.
/// Without the tag both fingerprint alike and merge into a single
/// wrong-width temporary the narrower site then reads.
///
/// `Ord` exists only to give commutative operands a canonical order —
/// `a + b` and `b + a` must fingerprint alike. The order itself carries no
/// meaning.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(super) enum Key {
    Local(u32),
    Param(u32),
    SelfExpr,
    Int(i128, u8),
    Bool(bool),
    Char(char),
    FloatBits(u64, u8),
    /// The overflow meaning is part of the fingerprint: `a + b` and
    /// `a.wrappingAdd(b)` agree below the window and part ways above it, so
    /// one standing in for the other would drop a trap or invent one.
    Arith(ArithOp, ArithOverflow, Box<Key>, Box<Key>),
    Bit(BitOp, Box<Key>, Box<Key>),
    /// The `bool` is the signedness witness (`true` = signed). An ordered
    /// comparison lowers to `S*` vs `U*` predicates from
    /// [`axle_hir::expr::HirCmpBinary::signedness`], a fact codegen reads; two
    /// structurally-identical comparisons of different signedness compute
    /// different results, so — like [`width_tag`] for a literal's width —
    /// the witness is part of the fingerprint and they never wrongly merge.
    Cmp(CmpOp, bool, Box<Key>, Box<Key>),
    Unary(UnaryOp, Box<Key>),
}

/// A compact scalar discriminant for a numeric literal leaf's type, so two
/// structurally-identical all-literal trees never share a fingerprint unless
/// they are the same value.
///
/// **Derived from [`axle_common::IntKind`], not enumerated**, and that is the
/// point: a hand-written table over the type variants answers this question a
/// second time, and the day it falls behind the enum the new kind silently
/// joins whatever bucket the wildcard arm names. Two literal trees sharing a
/// fingerprint are merged by CSE, so the fallout is a value of one type
/// standing in for a value of another — a miscompile with nothing to report it.
///
/// Width and signedness both discriminate: `100 : i32` and `100 : u32` hold the
/// same bits and are not the same value under `/`, `>>` or `<`, so they must
/// not merge. Non-scalar / unresolved types map to `0`; they never reach a
/// keyed literal leaf.
fn width_tag(ty: &HirType) -> u8 {
    if let Some(kind) = ty.int_kind() {
        // Width in the low bits, signedness in the top one — so a new width or
        // a new signedness is a new tag without anyone editing this.
        let width = (kind.bits() / 8) as u8;
        return if kind.is_signed() {
            width
        } else {
            width | 0x80
        };
    }
    match ty {
        HirType::F32 => 5,
        HirType::F64 => 6,
        _ => 0,
    }
}

/// Per-run memo of the structural key of each node, keyed by the node's
/// heap **address** (`*const HirExpr as usize`). Sound only while the
/// cached nodes stay live at fixed addresses; the caller therefore clears
/// it whenever a statement is moved (see [`super`]'s rewrite loop). A hit
/// is always the identical node, so the served key is always right.
pub(super) type KeyCache = HashMap<usize, Option<Key>>;

/// The stable identity of `e` within the cache's lifetime — its address.
fn node_addr(e: &HirExpr) -> usize {
    ptr::from_ref(e) as usize
}

/// What a key query reads: the writes visible at the current position and the
/// per-run memo of keyed nodes.
pub(super) struct KeyScope<'a> {
    pub(super) writes: &'a BlockWrites,
    pub(super) cache: &'a mut KeyCache,
}

impl KeyScope<'_> {
    /// Structural key of `e` gated by the writes visible at the current
    /// position: `None` when `e` is not a pure-arith tree, contains a
    /// `Div` / `Mod` that can trap, or reads a binding written at-or-before this position.
    ///
    /// The `writes` guard keeps the whole-block contract intact — a key never
    /// survives when one of its operands is unstable at the query position —
    /// only the *set* passed is position-sensitive.
    pub(super) fn key_of(&mut self, e: &HirExpr) -> Option<Key> {
        let key = struct_key(e, self.cache)?;
        (!key_reads_written(&key, self.writes)).then_some(key)
    }

    /// The key of `e` when its root is an arithmetic operator — the only shapes
    /// worth a temporary (a bare leaf is free to recompute).
    pub(super) fn operator_key(&mut self, e: &HirExpr) -> Option<Key> {
        let is_operator_root = matches!(
            e.kind,
            HirExprKind::Unary(_)
                | HirExprKind::ArithBinary(_)
                | HirExprKind::BitBinary(_)
                | HirExprKind::CmpBinary(_)
        );
        if is_operator_root {
            self.key_of(e)
        } else {
            None
        }
    }
}

/// Memoised structural key (position-independent): builds the fingerprint
/// once per node identity and reuses it while that node stays live.
fn struct_key(e: &HirExpr, cache: &mut KeyCache) -> Option<Key> {
    let addr = node_addr(e);
    if let Some(cached) = cache.get(&addr) {
        return cached.clone();
    }
    let key = compute_struct_key(e, cache);
    cache.insert(addr, key.clone());
    key
}

/// The uncached recursion behind [`struct_key`] — pure structure, no
/// writes gate. A `Div` / `Mod` is keyed only when
/// [`HirArithBinary::division_cannot_trap`] holds, and an `+ - *` only when it
/// cannot abort on overflow, so materialising the key once, before the first
/// use, can never move or merge a trap.
fn compute_struct_key(e: &HirExpr, cache: &mut KeyCache) -> Option<Key> {
    match &e.kind {
        HirExprKind::Local(l) => Some(Key::Local(l.0)),
        HirExprKind::Param(p) => Some(Key::Param(p.0)),
        HirExprKind::SelfExpr => Some(Key::SelfExpr),
        HirExprKind::IntLiteral(v) => Some(Key::Int(*v, width_tag(&e.ty))),
        HirExprKind::BoolLiteral(b) => Some(Key::Bool(*b)),
        HirExprKind::CharLiteral(c) => Some(Key::Char(*c)),
        HirExprKind::FloatLiteral(f) => Some(Key::FloatBits(f.to_bits(), width_tag(&e.ty))),
        HirExprKind::Unary(u) => {
            let operand = struct_key(&u.operand, cache)?;
            Some(Key::Unary(u.op, Box::new(operand)))
        }
        HirExprKind::ArithBinary(ab) if is_keyable_arith(ab) => {
            let lhs = struct_key(&ab.lhs, cache)?;
            let rhs = struct_key(&ab.rhs, cache)?;
            let (l, r) = OperandOrder::of_arith(ab).canonical(Box::new(lhs), Box::new(rhs));
            Some(Key::Arith(ab.op, ab.exactness.meaning, l, r))
        }
        HirExprKind::BitBinary(bb) => {
            let lhs = struct_key(&bb.lhs, cache)?;
            let rhs = struct_key(&bb.rhs, cache)?;
            let (l, r) = OperandOrder::of_bit(bb.op).canonical(Box::new(lhs), Box::new(rhs));
            Some(Key::Bit(bb.op, l, r))
        }
        HirExprKind::CmpBinary(cb) => {
            let lhs = struct_key(&cb.lhs, cache)?;
            let rhs = struct_key(&cb.rhs, cache)?;
            let (l, r) = OperandOrder::of_cmp(cb.op).canonical(Box::new(lhs), Box::new(rhs));
            Some(Key::Cmp(cb.op, cb.signedness.is_signed(), l, r))
        }
        // A division that can trap, memory reads, calls, allocations, control
        // flow, string concat, casts — not a fingerprint root here: the pass
        // descends *through* the read-only carriers to reach the arith
        // inside them, but the carrier node itself is never keyed.
        _ => None,
    }
}

/// Whether `arith` is a value rather than a possible trap, under the language's
/// plain-operator policy.
fn is_keyable_arith(arith: &HirArithBinary) -> bool {
    is_keyable_arith_under(arith, ArithOverflow::PLAIN_OPERATOR)
}

/// Whether `arith` is a value rather than a possible trap under `policy`: a
/// `+ - *` that cannot abort on overflow, and a division the stamps prove total
/// for any dividend.
///
/// The key does not carry the overflow proof, so an unproven sum that can abort
/// and a proven one would share a fingerprint and merge, dropping the abort.
fn is_keyable_arith_under(arith: &HirArithBinary, policy: PlainOverflow) -> bool {
    match arith.op {
        ArithOp::Add | ArithOp::Sub | ArithOp::Mul => !arith.can_trap_on_overflow_under(policy),
        ArithOp::Div | ArithOp::Mod => arith.division_cannot_trap(),
    }
}

/// Whether swapping an operator's operands leaves its value unchanged.
#[derive(Clone, Copy)]
enum OperandOrder {
    /// `a op b` and `b op a` agree: the operands are put in a fixed order.
    Commutative,
    /// The operand positions carry meaning and are kept.
    Positional,
}

impl OperandOrder {
    /// Float `Add` / `Mul` opt out. They *are* commutative in IEEE-754, but
    /// which NaN payload a hardware unit propagates for `a + b` versus `b + a`
    /// is implementation-defined, and this pass never trades a bit pattern for
    /// a saved instruction. Associativity is never normalised for any type —
    /// that one genuinely changes float results.
    fn of_arith(arith: &HirArithBinary) -> Self {
        if matches!(arith.op, ArithOp::Add | ArithOp::Mul) && !arith.unified_ty.is_float() {
            Self::Commutative
        } else {
            Self::Positional
        }
    }

    fn of_bit(op: BitOp) -> Self {
        if matches!(op, BitOp::And | BitOp::Or | BitOp::Xor) {
            Self::Commutative
        } else {
            Self::Positional
        }
    }

    /// `x == y` and `y == x` agree on every input, NaN included (both answer
    /// `false`). The ordered predicates do not commute.
    fn of_cmp(op: CmpOp) -> Self {
        if matches!(op, CmpOp::Eq | CmpOp::NotEq) {
            Self::Commutative
        } else {
            Self::Positional
        }
    }

    /// Order the operands so `a + b` and `b + a` fingerprint alike and the
    /// second reuses the first's temporary. The ordering relation is arbitrary;
    /// only its totality and stability matter.
    fn canonical(self, l: Box<Key>, r: Box<Key>) -> (Box<Key>, Box<Key>) {
        match self {
            Self::Commutative if r < l => (r, l),
            Self::Commutative | Self::Positional => (l, r),
        }
    }
}

/// `true` when the fingerprint reads any binding in `writes` — the
/// position-sensitive availability gate. Walks the key's leaves.
fn key_reads_written(key: &Key, writes: &BlockWrites) -> bool {
    match key {
        Key::Local(l) => writes.locals.contains(&LocalId::new(*l)),
        Key::Param(p) => writes.params.contains(&ParamId::new(*p)),
        Key::Arith(_, _, a, b) | Key::Bit(_, a, b) | Key::Cmp(_, _, a, b) => {
            key_reads_written(a, writes) || key_reads_written(b, writes)
        }
        Key::Unary(_, a) => key_reads_written(a, writes),
        Key::SelfExpr | Key::Int(..) | Key::Bool(_) | Key::Char(_) | Key::FloatBits(..) => false,
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::HirNodeId;
    use axle_hir_core::stamp::{PassId, Reason, Stamped};
    use axle_hir_core::ty::ScalarSignedness;
    use axle_hir_core::verdict::{ArithFit, OverflowSafety};

    use axle_hir::expr::HirCmpBinary;

    use super::*;

    fn local(id: u32) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::new(0, 1),
            HirType::I32,
            HirExprKind::Local(LocalId::new(id)),
        )
    }

    fn cmp(op: CmpOp, signedness: ScalarSignedness) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::new(0, 1),
            HirType::Bool,
            HirExprKind::CmpBinary(HirCmpBinary {
                op,
                lhs: Box::new(local(0)),
                rhs: Box::new(local(1)),
                unified_ty: HirType::I32,
                signedness,
            }),
        )
    }

    /// Two ordered comparisons that differ ONLY in signedness lower to
    /// different predicates (`slt` vs `ult`), so their fingerprints must
    /// differ — else CSE would merge them into one wrong-signedness temporary
    /// the other site then reads. The sibling of the width-tag guard.
    #[test]
    fn test_cmp_key_differs_by_signedness() {
        // Keep both expressions alive at distinct addresses so the
        // identity-keyed cache never serves one's key for the other.
        let signed_e = cmp(CmpOp::Less, ScalarSignedness::Signed);
        let unsigned_e = cmp(CmpOp::Less, ScalarSignedness::Unsigned);
        let writes = BlockWrites::default();
        let mut cache = KeyCache::new();
        let mut scope = KeyScope {
            writes: &writes,
            cache: &mut cache,
        };
        let signed = scope.key_of(&signed_e);
        let unsigned = scope.key_of(&unsigned_e);
        assert!(signed.is_some(), "an ordered comparison forms a key");
        assert_ne!(
            signed, unsigned,
            "signed and unsigned `<` must not share a fingerprint"
        );
    }

    fn sum(exactness: OverflowSafety) -> HirArithBinary {
        HirArithBinary {
            div: None,
            signedness: Default::default(),
            op: ArithOp::Add,
            lhs: Box::new(local(0)),
            rhs: Box::new(local(1)),
            unified_ty: HirType::I32,
            exactness,
        }
    }

    fn proven_to_fit() -> OverflowSafety {
        let mut safety = OverflowSafety::default();
        safety.set_fit(Stamped::new(
            ArithFit::Proven,
            PassId::ArithFit,
            Reason::OperandsFitTheWindow,
        ));
        safety
    }

    /// An unproven plain sum is a value only when the plain operator wraps: under
    /// a trapping policy it can abort, and keying it would merge it with a proven
    /// sum of the same operands and drop the abort.
    #[test]
    fn test_is_keyable_arith_unproven_plain_sum_follows_the_policy() {
        let unproven = sum(OverflowSafety::default());
        assert!(!is_keyable_arith_under(&unproven, PlainOverflow::Traps));
        assert!(is_keyable_arith_under(&unproven, PlainOverflow::Wraps));
    }

    #[test]
    fn test_is_keyable_arith_proven_sum_is_keyed_under_both_policies() {
        let proven = sum(proven_to_fit());
        assert!(is_keyable_arith_under(&proven, PlainOverflow::Traps));
        assert!(is_keyable_arith_under(&proven, PlainOverflow::Wraps));
    }

    /// Control: same signedness → same key. The witness does not over-split
    /// genuinely-identical comparisons.
    #[test]
    fn test_cmp_key_equal_for_same_signedness() {
        let a_e = cmp(CmpOp::Less, ScalarSignedness::Signed);
        let b_e = cmp(CmpOp::Less, ScalarSignedness::Signed);
        let writes = BlockWrites::default();
        let mut cache = KeyCache::new();
        let mut scope = KeyScope {
            writes: &writes,
            cache: &mut cache,
        };
        let a = scope.key_of(&a_e);
        let b = scope.key_of(&b_e);
        assert_eq!(a, b, "identical comparisons still share one key");
    }
}
