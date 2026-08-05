//! Size-effect summaries — the substrate of the interprocedural
//! conditional-fault elision (Stage 2).
//!
//! Per `(function, tracked binding)`, a **sound lower bound on how the function
//! changes that container's logical size** — the field its length accessor
//! returns (`ArrayList.size()` → `len`). The relational dataflow reads these to
//! model a `container.add(v)` call as a `+k` shift of the container's
//! `ContainerSize` term (turning `size == h.size()` into `size < h.size()`), and
//! a read-only `container.set/get` as a non-shrinking call (whose `X ≤ size`
//! lower edges survive).
//!
//! **Fail-closed.** The lattice bottom is [`SizeEffect::Unknown`] — a store that
//! is not an increment (`self.len = 0`, `self.len = self.len - 1`), an opaque /
//! native / indirect callee, a rebind of the tracked binding, or a call-graph
//! cycle all collapse to `Unknown`, and a caller that sees `Unknown` kills the
//! container's size edges (a kept check, never a wrong elision). Nothing here is
//! container-specific: the effect is derived structurally from the function's
//! own body, no trusted table.
//!
//! The live dataflow consumes these summaries through the `ContainerSize`
//! transfer (`crate::hir_analyses::relational::cfg`'s call-effect scan → the solver's size-effect
//! re-assertion) and the interprocedural entry-fact query.

use std::collections::{HashMap, HashSet};

use axle_hir::{
    FunctionId, HirBlock, HirExpr, HirExprKind, HirProgram, HirStmtKind, HirType, TypeId,
};

use crate::hir_analyses::relational::grow::method_table;

mod derive;
use derive::Ctx;

/// A sound lower bound on a function's effect on a tracked container's size
/// field, from entry to exit, over **every** path.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum SizeEffect {
    /// On every path, `size_post ≥ size_pre + k`, with `k ≥ 0`. `AtLeast(0)` is
    /// pure non-shrinking (`size` unchanged or grown); `AtLeast(k>0)` is a
    /// guaranteed append of at least `k`.
    AtLeast(i64),
    /// Could shrink, reset, or is unanalysable — no size relation survives.
    Unknown,
}

impl SizeEffect {
    /// Sequential composition `self ; other` — the deltas add (a shrink on
    /// either side poisons the whole).
    fn then(self, other: SizeEffect) -> SizeEffect {
        match (self, other) {
            (SizeEffect::AtLeast(a), SizeEffect::AtLeast(b)) => {
                SizeEffect::AtLeast(a.saturating_add(b))
            }
            _ => SizeEffect::Unknown,
        }
    }

    /// Branch meet `self ⊓ other` — the guaranteed-across-both-arms lower bound
    /// (`min` of the deltas; `Unknown` if either arm can shrink).
    fn meet(self, other: SizeEffect) -> SizeEffect {
        match (self, other) {
            (SizeEffect::AtLeast(a), SizeEffect::AtLeast(b)) => SizeEffect::AtLeast(a.min(b)),
            _ => SizeEffect::Unknown,
        }
    }

    /// A loop body run zero-or-more times: a non-shrinking body still only
    /// guarantees the zero-iteration case (`AtLeast(0)`); a shrinking body stays
    /// `Unknown`.
    fn loop_of(self) -> SizeEffect {
        match self {
            SizeEffect::AtLeast(k) if k >= 0 => SizeEffect::AtLeast(0),
            _ => SizeEffect::Unknown,
        }
    }

    /// `true` when the effect is provably non-shrinking (`size_post ≥ size_pre`).
    pub(super) fn is_non_shrinking(self) -> bool {
        matches!(self, SizeEffect::AtLeast(k) if k >= 0)
    }
}

/// The computed effect of every user function on each of its parameters (indexed
/// `0 = self` for a method). Absent ⟹ `Unknown` (fail closed).
pub(super) struct SizeEffects {
    /// `(fid, param_index) → effect on that param's container size field`.
    map: HashMap<(FunctionId, usize), SizeEffect>,
}

impl SizeEffects {
    /// The effect `fid` has on the container passed as parameter `param`
    /// (`0 = self`). `Unknown` for anything not positively derived.
    pub(super) fn effect(&self, fid: FunctionId, param: usize) -> SizeEffect {
        self.map
            .get(&(fid, param))
            .copied()
            .unwrap_or(SizeEffect::Unknown)
    }
}

/// Derive the size-effect of every user function on every one of its
/// container-typed parameters, resolving callee effects through a
/// cycle-guarded memoised computation (a cycle ⟹ `Unknown`).
pub(super) fn size_effects(program: &HirProgram) -> SizeEffects {
    let table = method_table(program);
    let size_fields = size_field_by_class(program);
    let mut ctx = Ctx::new(program, &table, &size_fields);
    let mut map = HashMap::new();
    for f in program.iter_user_functions() {
        for (idx, p) in f.params.iter().enumerate() {
            if class_of(&p.ty).is_some_and(|c| size_fields.contains_key(&c)) {
                let e = ctx.effect_of(f.id, idx);
                map.insert((f.id, idx), e);
            }
        }
    }
    SizeEffects { map }
}

/// The `FunctionId`s of every recognised **length accessor** — a method whose
/// body is a single `return self.<F>` where `F` is its class's size field. A
/// call to one of these on a container `place` reads that container's logical
/// size (the `Term::ContainerSize(place)` the interprocedural chain rides).
pub(super) fn length_accessor_fids(program: &HirProgram) -> HashSet<FunctionId> {
    let size_fields = size_field_by_class(program);
    let mut out = HashSet::new();
    for f in program.iter_user_functions() {
        let Some(class) = f.kind.class() else {
            continue;
        };
        let Some(&field) = size_fields.get(&class) else {
            continue;
        };
        if sole_self_field_return(&f.body) == Some(field) {
            out.insert(f.id);
        }
    }
    out
}

/// A class → the field slot its length accessor returns (`ArrayList` → `len`).
/// A class with no single such accessor, or several disagreeing ones, is absent
/// (its containers are untracked — fail closed).
pub(super) fn size_field_by_class(program: &HirProgram) -> HashMap<TypeId, u32> {
    let mut candidates: HashMap<TypeId, HashSet<u32>> = HashMap::new();
    for f in program.iter_user_functions() {
        let Some(class) = f.kind.class() else {
            continue;
        };
        if int_bits(&f.return_type).is_none() {
            continue;
        }
        if let Some(field) = sole_self_field_return(&f.body) {
            candidates.entry(class).or_default().insert(field);
        }
    }
    candidates
        .into_iter()
        .filter_map(
            |(c, fs)| match fs.into_iter().collect::<Vec<_>>().as_slice() {
                // Exactly one accessor field: the class's tracked size slot.
                [field] => Some((c, *field)),
                _ => None,
            },
        )
        .collect()
}

/// The field `F` when `body` is a single `return self.<F> [as T]`, else `None`.
fn sole_self_field_return(body: &HirBlock) -> Option<u32> {
    let ret = if let Some(r) = &body.result {
        r
    } else {
        body.stmts.iter().find_map(|s| match &s.kind {
            HirStmtKind::Return(Some(e)) => Some(e),
            _ => None,
        })?
    };
    self_field(peel_cast(ret))
}

/// The class a container-typed parameter names, peeling ownership / borrow /
/// nullable / arena / pointer wrappers to reach the underlying `User` type.
pub(super) fn class_of(ty: &HirType) -> Option<TypeId> {
    if let HirType::User(id) = ty {
        Some(*id)
    } else if let HirType::HeapOwned(inner)
    | HirType::HeapShared(inner)
    | HirType::HeapWeak(inner)
    | HirType::Borrow(inner)
    | HirType::Nullable(inner) = ty
    {
        class_of(inner)
    } else if let HirType::ArenaRef(inner, _) = ty {
        class_of(inner)
    } else if let HirType::Ptr(Some(inner)) = ty {
        class_of(inner)
    } else {
        None
    }
}

fn self_field(e: &HirExpr) -> Option<u32> {
    if let HirExprKind::Field(f) = &e.kind {
        matches!(
            &f.receiver.kind,
            HirExprKind::SelfExpr | HirExprKind::Param(_)
        )
        .then_some(f.index)
    } else {
        None
    }
}

fn peel_cast(e: &HirExpr) -> &HirExpr {
    if let HirExprKind::Cast(c) = &e.kind {
        peel_cast(&c.expr)
    } else {
        e
    }
}

fn int_bits(ty: &HirType) -> Option<u32> {
    if matches!(ty, HirType::I8) {
        Some(8)
    } else if matches!(ty, HirType::I16) {
        Some(16)
    } else if matches!(ty, HirType::I32) {
        Some(32)
    } else if matches!(ty, HirType::I64) {
        Some(64)
    } else {
        None
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::{analyze_with_opts, AnalyzeOptions};
    use axle_lexer::tokenize;
    use axle_parser::parse;

    /// A `MiniVec` whose size field is `len` (returned by `size()`), plus the
    /// four canonical mutators (`add` appends 1, `set` is read/write-in-place,
    /// `clear`/`pop` shrink) and two free helpers threading the container.
    const SRC: &str = r#"
class MiniVec {
    data : i64[];
    len  : i64;
    cap  : i64;
    constructor() {
        self.cap = 8;
        self.len = 0;
        self.data = malloc<i64>(8);
    }
    fn __growTo(mut self, newCap : i64) : void {
        let oldData : i64[] = self.data;
        self.data = malloc<i64>(newCap);
        self.cap = newCap;
        let i : i64 = 0;
        while (i < self.len) { self.data[i] = oldData[i]; i = i + 1; }
    }
    fn size(self) : i64 { return self.len; }
    fn add(mut self, value : i64) : void {
        if (self.len >= self.cap) { self.__growTo(self.cap * 2); }
        self.data[self.len] = value;
        self.len = self.len + 1;
    }
    fn setAt(mut self, i : i64, value : i64) : void { self.data[i] = value; }
    fn clear(mut self) : void { self.len = 0; }
    fn pop(mut self) : void { self.len = self.len - 1; }
}
fn push2(v : MiniVec) : void { v.add(1); v.add(2); }
fn readOnly(v : MiniVec) : i64 { return v.size(); }
"#;

    fn hir() -> HirProgram {
        let toks = tokenize(SRC).expect("lex");
        let prog = parse(toks).expect("parse");
        let meta = axle_hir::stdlib_metadata::StdlibMetadata::decode(axle_stdlib::STDLIB_METADATA)
            .expect("stdlib meta");
        analyze_with_opts(
            &prog,
            AnalyzeOptions::with_stdlib(&meta).with_require_main(false),
        )
        .expect("analyze")
    }

    /// The effect on `self` (param 0) of the method / free function whose name
    /// ends with `suffix`.
    fn effect(prog: &HirProgram, effects: &SizeEffects, suffix: &str) -> SizeEffect {
        let f = prog
            .iter_user_functions()
            .find(|f| f.name.rsplit(['.', ':']).next() == Some(suffix))
            .unwrap_or_else(|| panic!("function `{suffix}` not found"));
        effects.effect(f.id, 0)
    }

    #[test]
    fn test_size_effect_add_is_append_one() {
        let prog = hir();
        let e = size_effects(&prog);
        assert_eq!(effect(&prog, &e, "add"), SizeEffect::AtLeast(1));
    }

    #[test]
    fn test_size_effect_read_and_write_in_place_are_non_shrinking() {
        let prog = hir();
        let e = size_effects(&prog);
        assert_eq!(effect(&prog, &e, "size"), SizeEffect::AtLeast(0));
        assert_eq!(effect(&prog, &e, "setAt"), SizeEffect::AtLeast(0));
        assert_eq!(effect(&prog, &e, "__growTo"), SizeEffect::AtLeast(0));
    }

    #[test]
    fn test_size_effect_shrinking_mutators_are_unknown() {
        let prog = hir();
        let e = size_effects(&prog);
        // `self.len = 0` (reset) and `self.len = self.len - 1` (decrement) are
        // not increments — fail closed to `Unknown`, never a false non-shrink.
        assert_eq!(effect(&prog, &e, "clear"), SizeEffect::Unknown);
        assert_eq!(effect(&prog, &e, "pop"), SizeEffect::Unknown);
    }

    #[test]
    fn test_size_effect_composes_through_a_free_helper() {
        let prog = hir();
        let e = size_effects(&prog);
        // `push2` calls `v.add` twice on its container param — the deltas add.
        assert_eq!(effect(&prog, &e, "push2"), SizeEffect::AtLeast(2));
        assert_eq!(effect(&prog, &e, "readOnly"), SizeEffect::AtLeast(0));
    }
}
