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
//! transfer (`crate::hir_analyses::relational::graph::cfg`'s call-effect scan → the solver's size-effect
//! re-assertion) and the interprocedural entry-fact query.

use std::collections::{HashMap, HashSet};

use axle_hir::{FunctionId, HirProgram, TypeId};

use crate::hir_analyses::relational::domain::ty_facts::{class_of, int_bits};
use crate::hir_analyses::relational::fault::fault_lower::length_return;
use crate::hir_analyses::relational::methods::MethodTable;

mod derive;
use derive::Ctx;

/// A sound lower bound on a function's effect on a tracked container's size
/// field, from entry to exit, over **every** path.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum SizeEffect {
    /// On every path, `size_post ≥ size_pre + k`, with `k ≥ 0`. `AtLeast(0)` is
    /// pure non-shrinking (`size` unchanged or grown); `AtLeast(k>0)` is a
    /// guaranteed append of at least `k`.
    AtLeast(i128),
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
    pub(crate) fn is_non_shrinking(self) -> bool {
        matches!(self, SizeEffect::AtLeast(k) if k >= 0)
    }
}

/// The computed effect of every user function on each of its parameters (indexed
/// `0 = self` for a method). Absent ⟹ `Unknown` (fail closed).
pub(crate) struct SizeEffects {
    /// `(fid, param_index) → effect on that param's container size field`.
    map: HashMap<(FunctionId, usize), SizeEffect>,
}

impl SizeEffects {
    /// The effect `fid` has on the container passed as parameter `param`
    /// (`0 = self`). `Unknown` for anything not positively derived.
    pub(crate) fn effect(&self, fid: FunctionId, param: usize) -> SizeEffect {
        self.map
            .get(&(fid, param))
            .copied()
            .unwrap_or(SizeEffect::Unknown)
    }
}

/// Derive the size-effect of every user function on every one of its
/// container-typed parameters, resolving callee effects through a
/// cycle-guarded memoised computation (a cycle ⟹ `Unknown`).
pub(crate) fn size_effects(program: &HirProgram) -> SizeEffects {
    let table = MethodTable::build(program);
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

/// A recognised length accessor: the class it belongs to, the size field it
/// returns and the bit width of its return type.
#[derive(Clone, Copy)]
pub(crate) struct LengthAccessor {
    pub(crate) class: TypeId,
    pub(crate) field: u32,
    pub(crate) len_bits: u32,
}

/// Every recognised length accessor, keyed by `FunctionId` — the single
/// recognition of a container's size getter. It is built from `length_return`,
/// the one predicate the accessor stamp is built from, so a consumer reads the
/// same fact the stamp records rather than a second reading of the body. A
/// `recv.<accessor>()` reads `recv`'s logical size (the `Term::ContainerSize`
/// the interprocedural chain rides).
pub(crate) fn length_accessors(program: &HirProgram) -> HashMap<FunctionId, LengthAccessor> {
    let mut out = HashMap::new();
    for f in program.iter_user_functions() {
        // A length accessor returns `self.<F>` — it needs a **receiver**, not
        // merely a class. A `static fn` has one too (`class()` is `Some`), but its
        // `Param(0)` is an ordinary argument, so a body `return o.<F>` reads that
        // argument's field, not the class's own size. Recognising it would make a
        // guard `x.f(y)` read as `x.size()` — a bound over the wrong object.
        let Some(recv) = f.receiver_param() else {
            continue;
        };
        let Some(class) = f.kind.class() else {
            continue;
        };
        let Some(field) = length_return(&f.body, Some(recv)) else {
            continue;
        };
        let Some(len_bits) = int_bits(&f.return_type) else {
            continue;
        };
        out.insert(
            f.id,
            LengthAccessor {
                class,
                field,
                len_bits,
            },
        );
    }
    out
}

/// The `FunctionId`s of every recognised length accessor whose class exposes that
/// field as its size slot.
pub(crate) fn length_accessor_fids(program: &HirProgram) -> HashSet<FunctionId> {
    let size_fields = size_field_by_class(program);
    length_accessors(program)
        .into_iter()
        .filter(|(_, a)| size_fields.get(&a.class) == Some(&a.field))
        .map(|(fid, _)| fid)
        .collect()
}

/// A class → the field slot its length accessor returns (`ArrayList` → `len`).
/// A class with no single such accessor, or several disagreeing ones, is absent
/// (its containers are untracked — fail closed).
pub(crate) fn size_field_by_class(program: &HirProgram) -> HashMap<TypeId, u32> {
    let mut candidates: HashMap<TypeId, HashSet<u32>> = HashMap::new();
    for a in length_accessors(program).values() {
        candidates.entry(a.class).or_default().insert(a.field);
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

/// Per class, the bit width a container's logical size fits in — the **widest**
/// of the class's recognised length accessors' return types. The widest is the
/// fail-closed choice: a narrower width would let the guard's
/// `index_bits >= len_bits` gate admit a cast the widest accessor's value can
/// truncate.
pub(crate) fn length_bits_by_class(program: &HirProgram) -> HashMap<TypeId, u32> {
    let size_fields = size_field_by_class(program);
    let mut out: HashMap<TypeId, u32> = HashMap::new();
    for a in length_accessors(program).values() {
        if size_fields.get(&a.class) == Some(&a.field) {
            out.entry(a.class)
                .and_modify(|w| *w = (*w).max(a.len_bits))
                .or_insert(a.len_bits);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use axle_hir::stdlib_metadata::StdlibMetadata;

    use axle_lexer::tokenize;
    use axle_parser::parse;

    use super::*;
    use crate::{analyze_with_opts, AnalyzeOptions};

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
        let mut i : i64 = 0;
        while (i < self.len) { self.data[i] = oldData[i]; i = i + 1; }
    }
    pub fn size(self) : i64 { return self.len; }
    pub fn lenOf(self, other : MiniVec) : i64 { return other.len; }
    static fn lenOfStatic(o : MiniVec) : i64 { return o.len; }
    pub fn add(mut self, value : i64) : void {
        if (self.len >= self.cap) { self.__growTo(self.cap * 2); }
        self.data[self.len] = value;
        self.len = self.len + 1;
    }
    pub fn setAt(mut self, i : i64, value : i64) : void { self.data[i] = value; }
    fn clear(mut self) : void { self.len = 0; }
    fn pop(mut self) : void { self.len = self.len - 1; }
}
fn push2(v : MiniVec) : void { v.add(1); v.add(2); }
fn readOnly(v : MiniVec) : i64 { return v.size(); }
"#;

    fn hir() -> HirProgram {
        let toks = tokenize(SRC).expect("lex");
        let prog = parse(toks).expect("parse");
        let meta = StdlibMetadata::decode(axle_stdlib::STDLIB_METADATA).expect("stdlib meta");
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

    /// A method returning a **second** parameter's size field is not this class's
    /// length accessor: its value is that parameter's length, not the receiver's,
    /// so a guard read off `recv.lenOf(other)` would seed a receiver bound that is
    /// false whenever `other` is longer. Reddens when any `Field { receiver:
    /// Param(_) }` is accepted, not just `SelfExpr` / `Param(0)`.
    #[test]
    fn test_length_accessor_fids_rejects_a_second_param_size_field_read() {
        let prog = hir();
        let fids = length_accessor_fids(&prog);
        let fid = |suffix: &str| {
            prog.iter_user_functions()
                .find(|f| f.name.rsplit(['.', ':']).next() == Some(suffix))
                .unwrap_or_else(|| panic!("function `{suffix}` not found"))
                .id
        };
        assert!(
            !fids.contains(&fid("lenOf")),
            "a method reading its second parameter's size field is not this \
             class's length accessor"
        );
        // Non-vacuity: the genuine accessor is still recognised.
        assert!(fids.contains(&fid("size")));
    }

    /// A `static fn` has **no receiver**: its first parameter is an ordinary
    /// object, so `return o.<F>` reads *that object's* field, not the enclosing
    /// class's own size. `class()` returns `Some` for a static method, so a
    /// recognition that filters on it alone accepts the shape and marks
    /// `lenOfStatic` as `MiniVec`'s length accessor — then a guard `x.f(y)` at
    /// some call site is read as `x.size()`, a bound over the wrong object. The
    /// fix requires a real receiver; this reddens on the `class()`-only filter.
    #[test]
    fn test_length_accessor_fids_rejects_a_static_method_reading_a_parameter_size_field() {
        let prog = hir();
        let fids = length_accessor_fids(&prog);
        let fid = |suffix: &str| {
            prog.iter_user_functions()
                .find(|f| f.name.rsplit(['.', ':']).next() == Some(suffix))
                .unwrap_or_else(|| panic!("function `{suffix}` not found"))
                .id
        };
        assert!(
            !fids.contains(&fid("lenOfStatic")),
            "a static fn reading its parameter's size field is not the class's \
             length accessor — it has no receiver"
        );
        // Non-vacuity: the genuine receiver accessor is still recognised.
        assert!(fids.contains(&fid("size")));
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
