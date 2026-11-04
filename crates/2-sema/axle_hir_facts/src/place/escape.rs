//! Which locals of a body can outlive its frame — one fact, read by every walk
//! that has to decide whether a value stored in an aggregate is freeable.
//!
//! # Why one place
//!
//! A field store into a **trivially finalized struct value**
//! (`Line { src: line }`) dies with the frame, so the string it copied stays
//! freeable; a store into any other aggregate may not. The retention scan and the
//! owned-string disqualifier both ask that question, and two local answers would
//! disagree — one frees what the other leaks. It is stated here once.
//!
//! # The rule
//!
//! A local escapes when its value reaches a position that outlives the call:
//!
//! - a `return`, a `throw`, the function body's tail;
//! - a store into storage the call does not own — a class receiver, a
//!   parameter, a deref, a struct that carries a teardown;
//! - a `spawn` argument;
//! - an argument to a callee that retains it (the caller's own predicate);
//! - anything it feeds a local that escapes (see below).
//!
//! The last point is a **dependence edge**. `let f = after.field(1)` hands `f` a
//! struct the callee copied out of `after`, so if `f` escapes, `after` did too —
//! and with it the string `after` copied. A call whose result is a fresh value
//! is not an edge: a concat's result is a new buffer, and treating it as one
//! would pin every operand of every concatenation. Nor is a value whose type
//! owns no resource, transitively — a `Size` of two floats a call hands back
//! carries no pointer, so the receiver it read does not leave the frame with it.
//!
//! Language-level value semantics, not layering: this module names Axle's HIR
//! but decides nothing codegen reads.

use std::collections::{HashMap, HashSet};

use axle_hir::visitor::{walk_hir_block, walk_hir_expr, walk_hir_stmt, HirVisit};
use axle_hir::{
    collect_local_reads, HirCallTarget, HirExpr, HirExprKind, HirFunction, HirLValue, HirProgram,
    HirStmt, HirStmtKind, HirType, HirTypeDef, LocalId, TypeId,
};

use super::alias;

/// A body's escaping locals, answerable by id.
#[derive(Debug, Default)]
pub struct FrameEscapes {
    escaping: HashSet<u32>,
}

/// The value-type and callee facts one frame's scan asks about.
///
/// They differ by caller — the string disqualifier has no freshness verdict to
/// give — and they travel together, so they are one named group rather than
/// three positionals (CONV-014). A caller that cannot answer a fact passes one
/// that answers the conservative side.
#[derive(Clone, Copy)]
pub struct FrameFacts<'a> {
    /// A struct value type with no registered teardown.
    pub is_trivial_struct: &'a dyn Fn(&HirType) -> bool,
    /// A value type that owns no resource, transitively
    /// ([`axle_hir::HirProgram::is_inert_value_ty`]): carrying it out of the
    /// frame carries no pointer out with it.
    pub owns_nothing: &'a dyn Fn(&HirType) -> bool,
    /// The callee keeps argument `i` past the call (`true` when unknown).
    pub retains_arg: &'a dyn Fn(&HirCallTarget, usize) -> bool,
}

impl FrameEscapes {
    /// Compute the escaping locals of `f`.
    pub fn of(f: &HirFunction, facts: &FrameFacts<'_>) -> Self {
        let mut scan = Scan {
            local_tys: f.locals.iter().map(|l| (l.id, l.ty.clone())).collect(),
            facts,
            deps: HashMap::new(),
            seeds: HashSet::new(),
        };
        walk_hir_block(&mut scan, &f.body);
        if let Some(tail) = &f.body.result {
            scan.seed(tail);
        }
        scan.escaping()
    }

    /// `true` when `local`'s value can outlive the frame that declares it.
    pub fn escapes(&self, local: LocalId) -> bool {
        self.escaping.contains(&local.0)
    }
}

/// The struct value types of `program` with no registered teardown.
///
/// A class is a pointer and never qualifies; a struct that owns a heap field
/// has a synthesised destructor, so it keeps everything it holds and is not
/// frame-confined.
pub fn trivial_struct_types(program: &HirProgram) -> HashSet<TypeId> {
    let destructors = program.destructor_classes();
    program
        .types
        .iter()
        .filter_map(|(id, def)| match def {
            HirTypeDef::Struct { .. } if !destructors.contains(id) => Some(*id),
            _ => None,
        })
        .collect()
}

/// The value types of `program` that own no resource, transitively
/// ([`axle_hir::HirProgram::is_inert_value_type`]).
///
/// Collected once because the recursion behind that query is per type, and the
/// scan asks the question of every expression it meets.
pub fn inert_value_types(program: &HirProgram) -> HashSet<TypeId> {
    program
        .types
        .iter()
        .map(|(id, _)| *id)
        .filter(|id| program.is_inert_value_type(*id))
        .collect()
}

struct Scan<'a, 'b> {
    local_tys: HashMap<LocalId, HirType>,
    facts: &'a FrameFacts<'b>,
    /// `dst` may carry what `sources` carry.
    deps: HashMap<LocalId, HashSet<LocalId>>,
    /// Locals whose value reaches an outliving position outright.
    seeds: HashSet<LocalId>,
}

impl Scan<'_, '_> {
    /// Record that `dst` may carry everything `value` carries.
    fn depend(&mut self, dst: LocalId, value: &HirExpr) {
        for source in self.carried_locals(value) {
            self.deps.entry(dst).or_default().insert(source);
        }
    }

    /// Record that everything `value` carries outlives the call.
    fn seed(&mut self, value: &HirExpr) {
        let carried = self.carried_locals(value);
        self.seeds.extend(carried);
    }

    /// A store into `target` of `value`. A field or element write through a
    /// **frame aggregate** keeps `value` with that aggregate; every other
    /// place hands it to storage the call does not own.
    fn store(&mut self, target: &HirLValue, value: &HirExpr) {
        match target {
            HirLValue::Local(id) => self.depend(*id, value),
            HirLValue::Param(_) | HirLValue::Deref(_) => self.seed(value),
            HirLValue::Field { receiver, .. } | HirLValue::Index { receiver, .. } => {
                match self.frame_struct_root(receiver) {
                    Some(root) => self.depend(root, value),
                    None => self.seed(value),
                }
            }
            HirLValue::Error => {}
        }
    }

    /// The local holding the frame aggregate `receiver` projects, when its root
    /// is a trivially finalized struct **value**.
    ///
    /// Only a **local** qualifies. A parameter or `self` may name the caller's
    /// storage, and a value copy's escape is the retention pass's question, so
    /// both fall to the conservative side and seed instead.
    fn frame_struct_root(&self, receiver: &HirExpr) -> Option<LocalId> {
        let receiver = alias::peel_transparent(receiver);
        match &receiver.kind {
            HirExprKind::Local(id) if self.is_trivial_struct_ty(self.local_tys.get(id)) => {
                Some(*id)
            }
            HirExprKind::Field(f) | HirExprKind::SafeField(f) => {
                self.frame_struct_root(&f.receiver)
            }
            _ => None,
        }
    }

    fn is_trivial_struct_ty(&self, ty: Option<&HirType>) -> bool {
        ty.is_some_and(|ty| (self.facts.is_trivial_struct)(ty))
    }

    /// The locals `value` may hand on.
    ///
    /// A scalar carries nothing. A value that **owns no resource, transitively**
    /// carries nothing either, whatever produced it: a `Size` of two floats a
    /// call hands back is a copy, so following the call into its operands would
    /// pin the receiver over a struct that holds no pointer. A **fresh value** —
    /// a string literal, a concat, a string-returning call — carries no operand
    /// for the same reason. Every other expression is followed, because it may
    /// be an alias of what it reads.
    fn carried_locals(&self, value: &HirExpr) -> HashSet<LocalId> {
        let value = alias::peel_transparent(value);
        if value.ty.is_value_primitive() {
            return HashSet::new();
        }
        if (self.facts.owns_nothing)(&value.ty) {
            return HashSet::new();
        }
        if !value.ty.can_carry_storage() && !value.ty.names_heap_storage() {
            return HashSet::new();
        }
        match &value.kind {
            HirExprKind::StringLiteral(_)
            | HirExprKind::ArithBinary(_)
            | HirExprKind::StringConcat { .. } => HashSet::new(),
            HirExprKind::Call(_) if matches!(value.ty, HirType::String) => HashSet::new(),
            _ => collect_local_reads(value),
        }
    }

    /// Close the dependence graph: a local that escapes hands its escape to
    /// everything it may carry, to a fixpoint.
    fn escaping(self) -> FrameEscapes {
        let mut escaping: HashSet<u32> = self.seeds.iter().map(|id| id.0).collect();
        loop {
            let mut grew = false;
            for (dst, sources) in &self.deps {
                if !escaping.contains(&dst.0) {
                    continue;
                }
                for source in sources {
                    grew |= escaping.insert(source.0);
                }
            }
            if !grew {
                return FrameEscapes { escaping };
            }
        }
    }
}

impl HirVisit for Scan<'_, '_> {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        match &stmt.kind {
            HirStmtKind::VariableDecl(decl) => {
                if let Some(init) = &decl.init {
                    self.depend(decl.local, init);
                }
            }
            HirStmtKind::Return(Some(value)) => self.seed(value),
            HirStmtKind::Throw(t) => self.seed(&t.value),
            _ => {}
        }
        walk_hir_stmt(self, stmt);
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        match &expr.kind {
            HirExprKind::Assign(assign) => self.store(&assign.target, &assign.value),
            HirExprKind::Compound(compound) => self.store(&compound.target, &compound.value),
            HirExprKind::Call(call) => {
                for (index, arg) in call.args.iter().enumerate() {
                    if (self.facts.retains_arg)(&call.target, index) {
                        self.seed(arg);
                    }
                }
            }
            HirExprKind::Spawn(spawn) => {
                for arg in spawn.launch_args() {
                    self.seed(arg);
                }
            }
            _ => {}
        }
        walk_hir_expr(self, expr);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::analyze_code;

    fn escapes(program: &HirProgram, function: &str, local: &str) -> bool {
        let f = program
            .functions
            .iter()
            .find(|f| f.name == function)
            .unwrap_or_else(|| panic!("no `{function}`"));
        let id = f
            .locals
            .iter()
            .find(|l| l.name == local)
            .unwrap_or_else(|| panic!("no local `{local}`"))
            .id;
        let trivial = trivial_struct_types(program);
        let facts = |ty: &HirType| match ty {
            HirType::User(id) => trivial.contains(id),
            _ => false,
        };
        FrameEscapes::of(
            f,
            &FrameFacts {
                is_trivial_struct: &facts,
                owns_nothing: &|ty| program.is_inert_value_ty(ty),
                retains_arg: &|_, _| false,
            },
        )
        .escapes(id)
    }

    #[test]
    fn test_a_returned_local_escapes() {
        let p = analyze_code(
            "struct Line { pub src : string = \"\"; }
fn take() : Line { let a : Line = Line { src: \"x\" }; return a; }
",
        )
        .expect("compiles");
        assert!(escapes(&p, "take", "a"));
    }

    #[test]
    fn test_a_local_only_read_in_the_frame_does_not_escape() {
        let p = analyze_code(
            "struct Line { pub src : string = \"\"; }
fn take() : i64 { let a : Line = Line { src: \"x\" }; return a.src.byteLength; }
",
        )
        .expect("compiles");
        assert!(!escapes(&p, "take", "a"));
    }

    #[test]
    fn test_a_local_copied_out_by_a_struct_returning_call_inherits_its_escape() {
        let p = analyze_code(
            "struct Field { pub src : string = \"\"; }
struct Line { pub src : string = \"\";
    pub fn field(self) : Field { return Field { src: self.src }; }
}
fn take() : Field {
    let a : Line = Line { src: \"x\" };
    let f : Field = a.field();
    return f;
}
",
        )
        .expect("compiles");
        assert!(
            escapes(&p, "take", "a"),
            "f carries a's storage, and f is returned"
        );
    }

    #[test]
    fn test_a_local_copied_out_by_a_struct_returning_call_stays_when_the_result_does() {
        let p = analyze_code(
            "struct Field { pub src : string = \"\"; }
struct Line { pub src : string = \"\";
    pub fn field(self) : Field { return Field { src: self.src }; }
}
fn take() : i64 {
    let a : Line = Line { src: \"x\" };
    let f : Field = a.field();
    return f.src.byteLength;
}
",
        )
        .expect("compiles");
        assert!(
            !escapes(&p, "take", "a"),
            "neither the copy nor its source leaves the frame"
        );
    }

    #[test]
    fn test_a_fresh_string_is_not_a_dependence_edge() {
        let p = analyze_code(
            "fn take() : string {
    let a : string = \"a\";
    let b : string = a + \"!\";
    return b;
}
",
        )
        .expect("compiles");
        assert!(
            !escapes(&p, "take", "a"),
            "a concat builds a fresh buffer: returning it does not hand on `a`"
        );
        assert!(escapes(&p, "take", "b"), "b is returned");
    }

    #[test]
    fn test_a_call_returning_an_inert_value_is_not_a_dependence_edge() {
        let p = analyze_code(
            "struct Size { pub w : i64; }
class Meter {
    v : i64;
    constructor(v : i64) { self.v = v; }
    pub fn size(self) : Size { return Size { w: self.v }; }
}
fn take() : Size {
    let a : Meter = new Meter(2);
    return a.size();
}
",
        )
        .expect("compiles");
        assert!(
            !escapes(&p, "take", "a"),
            "a `Size` of one integer carries nothing of the meter it read"
        );
    }
}
