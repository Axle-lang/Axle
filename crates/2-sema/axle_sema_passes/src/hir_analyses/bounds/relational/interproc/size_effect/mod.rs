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
//! transfer (`crate::hir_analyses::relational::graph::cfg`'s call-effect scan →
//! the solver's size-effect re-assertion) and the interprocedural entry-fact
//! query.

use std::collections::{HashMap, HashSet};

use axle_hir_core::ids::{FunctionId, TypeId};
use axle_hir_core::positions::FieldIndex;

use axle_hir::program::HirProgram;

use crate::hir_analyses::relational::fault::fault_lower::length_return;
use crate::hir_analyses::relational::methods::MethodTable;

mod derive;
mod tracked;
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
            (SizeEffect::Unknown, _) | (_, SizeEffect::Unknown) => SizeEffect::Unknown,
        }
    }

    /// Branch meet `self ⊓ other` — the guaranteed-across-both-arms lower bound
    /// (`min` of the deltas; `Unknown` if either arm can shrink).
    fn meet(self, other: SizeEffect) -> SizeEffect {
        match (self, other) {
            (SizeEffect::AtLeast(a), SizeEffect::AtLeast(b)) => SizeEffect::AtLeast(a.min(b)),
            (SizeEffect::Unknown, _) | (_, SizeEffect::Unknown) => SizeEffect::Unknown,
        }
    }

    /// A loop body run zero-or-more times: a non-shrinking body still only
    /// guarantees the zero-iteration case (`AtLeast(0)`); a shrinking body stays
    /// `Unknown`.
    fn loop_of(self) -> SizeEffect {
        match self {
            SizeEffect::AtLeast(k) if k >= 0 => SizeEffect::AtLeast(0),
            SizeEffect::AtLeast(_) | SizeEffect::Unknown => SizeEffect::Unknown,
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
///
/// Recognises the length accessors itself — for a caller with no other use for
/// their views. A caller that already holds a [`LengthTable`] passes it to
/// [`size_effects_with`] so the program is recognised once.
pub(crate) fn size_effects(program: &HirProgram) -> SizeEffects {
    size_effects_with(program, &LengthTable::build(program))
}

/// [`size_effects`] from an already built [`LengthTable`] — the size-slot view it
/// reads is one of that table's derivations, so nothing is re-recognised.
pub(crate) fn size_effects_with(program: &HirProgram, lengths: &LengthTable) -> SizeEffects {
    let table = MethodTable::build(program);
    let size_fields = lengths.size_fields();
    let mut ctx = Ctx::new(program, &table, size_fields);
    let mut map = HashMap::new();
    for f in program.iter_user_functions() {
        for (idx, p) in f.params.iter().enumerate() {
            if p.ty
                .pointee_class_id()
                .is_some_and(|c| size_fields.contains_key(&c))
            {
                let e = ctx.effect_of(f.id, idx);
                map.insert((f.id, idx), e);
            }
        }
    }
    SizeEffects { map }
}

/// Every recognised length accessor and the views derived from it, built once
/// per pass and queried.
///
/// The recognition is one program scan ([`recognise_length_accessors`]); the
/// answers a consumer needs — the accessors, the accessor ids, the class → size
/// slot map, the class → size width map, the memory-backed classes — are all
/// *derived* from that one scan rather than each re-running it.
///
/// A consumer that re-recognised per question would scan the program once per
/// question, and — worse — could read a state in which two of the answers
/// disagree.
pub(crate) struct LengthTable {
    accessors: HashMap<FunctionId, LengthAccessor>,
    fids: HashSet<FunctionId>,
    size_fields: HashMap<TypeId, FieldIndex>,
    bits: HashMap<TypeId, u32>,
    /// The classes whose size counts elements the stdlib keeps in memory.
    memory_backed: HashSet<TypeId>,
}

impl LengthTable {
    /// Recognise every length accessor once, then derive the other views.
    pub(crate) fn build(program: &HirProgram) -> Self {
        let accessors = recognise_length_accessors(program);
        let size_fields = size_fields_of(&accessors);
        let fids = accessors
            .iter()
            .filter(|(_, a)| size_fields.get(&a.class) == Some(&a.field))
            .map(|(fid, _)| *fid)
            .collect();
        let mut bits: HashMap<TypeId, u32> = HashMap::new();
        for a in accessors.values() {
            if size_fields.get(&a.class) == Some(&a.field) {
                bits.entry(a.class)
                    .and_modify(|w| *w = (*w).max(a.len_bits))
                    .or_insert(a.len_bits);
            }
        }
        let memory_backed = accessors
            .iter()
            .filter(|(fid, a)| {
                bits.contains_key(&a.class)
                    && program.function(**fid).member_name() == COLLECTION_SIZE_MEMBER
                    && is_stdlib_container(program, a.class)
            })
            .map(|(_, a)| a.class)
            .collect();
        Self {
            accessors,
            fids,
            size_fields,
            bits,
            memory_backed,
        }
    }

    /// Every recognised length accessor, keyed by [`FunctionId`].
    pub(crate) fn accessors(&self) -> &HashMap<FunctionId, LengthAccessor> {
        &self.accessors
    }

    /// The `FunctionId`s of every recognised length accessor whose class exposes
    /// that field as its size slot.
    pub(crate) fn fids(&self) -> &HashSet<FunctionId> {
        &self.fids
    }

    /// A class → the field slot its length accessor returns (`ArrayList` → `len`),
    /// for the classes that expose a single such slot.
    pub(crate) fn size_fields(&self) -> &HashMap<TypeId, FieldIndex> {
        &self.size_fields
    }

    /// The size slot of `class`, or `None` when it has no single recognised one.
    pub(crate) fn size_field(&self, class: TypeId) -> Option<FieldIndex> {
        self.size_fields.get(&class).copied()
    }

    /// The bit width `class`'s logical size fits in — the **widest** of its
    /// recognised length accessors' return types, or `None`. The widest is the
    /// fail-closed choice: a narrower width would let the guard's
    /// `index_bits >= len_bits` gate admit a cast the widest accessor's value can
    /// truncate.
    pub(crate) fn bits(&self, class: TypeId) -> Option<u32> {
        self.bits.get(&class).copied()
    }

    /// Whether `class` is a stdlib container, whose size counts elements held in
    /// memory and so stays under `axle_common::limits::STDLIB_CONTAINER_SIZE_MAX`.
    pub(crate) fn is_memory_backed(&self, class: TypeId) -> bool {
        self.memory_backed.contains(&class)
    }
}

/// The member every stdlib collection answers its element count through — the
/// `Collection::size` contract.
const COLLECTION_SIZE_MEMBER: &str = "size";

/// Whether `class` is a stdlib collection: declared by the stdlib and holding
/// its elements in an array field.
///
/// The recognition of a length accessor is structural (`return self.<field>`),
/// so a stdlib class with any integer getter would pass it.
///
/// The count is bounded by memory only for a class that keeps elements in
/// memory, which is what the array field says; a seed or a clock reading has
/// none.
fn is_stdlib_container(program: &HirProgram, class: TypeId) -> bool {
    (program.is_stdlib_build || program.is_stdlib_synthesized_class(class))
        && program
            .type_def(class)
            .class_fields()
            .is_some_and(|fields| fields.iter().any(|field| field.ty.is_array()))
}

/// A recognised length accessor: the class it belongs to, the size field it
/// returns and the bit width of its return type.
#[derive(Clone, Copy)]
pub(crate) struct LengthAccessor {
    pub(crate) class: TypeId,
    pub(crate) field: FieldIndex,
    pub(crate) len_bits: u32,
}

/// Recognise a container's size getter, keyed by `FunctionId` — the single,
/// one-scan recognition every [`LengthTable`] view is derived from. Built from
/// [`length_return`], the one predicate the accessor stamp is built from, so a
/// consumer reads the same fact the stamp records rather than a second reading
/// of the body.
///
/// A `recv.<accessor>()` reads `recv`'s logical size (the
/// `Term::ContainerSize` the interprocedural chain rides).
fn recognise_length_accessors(program: &HirProgram) -> HashMap<FunctionId, LengthAccessor> {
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
        let Some(len_bits) = f.return_type.int_bit_width() else {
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

/// A class → the field slot its length accessor returns (`ArrayList` → `len`).
/// A class with no single such accessor, or several disagreeing ones, is absent
/// (its containers are untracked — fail closed).
fn size_fields_of(accessors: &HashMap<FunctionId, LengthAccessor>) -> HashMap<TypeId, FieldIndex> {
    let mut candidates: HashMap<TypeId, HashSet<FieldIndex>> = HashMap::new();
    for a in accessors.values() {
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::analyze_code;

    /// A `MiniVec` whose size field is `len` (returned by `size()`), plus the
    /// four canonical mutators (`add` appends 1, `set` is read/write-in-place,
    /// `clear`/`pop` shrink) and two free helpers threading the container.
    const SRC: &str = r#"
class MiniVec {
    data : i64[];
    len  : i64;
    cap  : i64;
    MiniVec() {
        self.cap = 8;
        self.len = 0;
        self.data = new i64[8];
    }
    fn __growTo(mut self, newCap : i64) : void {
        let oldData : i64[] = self.data;
        self.data = new i64[newCap];
        self.cap = newCap;
        var i : i64 = 0;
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
fn push2(mut v : MiniVec) : void { v.add(1); v.add(2); }
fn readOnly(v : MiniVec) : i64 { return v.size(); }
"#;

    fn hir() -> HirProgram {
        analyze_code(SRC).expect("analyze")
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
        let fids = LengthTable::build(&prog).fids().clone();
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
        let fids = LengthTable::build(&prog).fids().clone();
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

    /// The class owning the `size` accessor of a program's fixture.
    fn size_class(prog: &HirProgram, table: &LengthTable) -> TypeId {
        let fid = prog
            .iter_user_functions()
            .find(|f| f.member_name() == "size")
            .expect("the fixture declares a size accessor")
            .id;
        table.accessors()[&fid].class
    }

    /// A count bounded by memory is a property of the stdlib's own collections.
    /// A user class may return any counter from `size`, so it keeps the width of
    /// its accessor alone.
    #[test]
    fn test_memory_backed_refuses_a_user_class() {
        let prog = hir();
        let table = LengthTable::build(&prog);
        assert!(!table.is_memory_backed(size_class(&prog, &table)));
    }

    #[test]
    fn test_memory_backed_admits_a_stdlib_collection() {
        let mut prog = hir();
        prog.is_stdlib_build = true;
        let table = LengthTable::build(&prog);
        assert!(table.is_memory_backed(size_class(&prog, &table)));
    }

    /// The recognition of an accessor is structural, so a stdlib class with a
    /// counter getter passes it; only a class that keeps elements in an array,
    /// answering through `size`, has a count memory bounds.
    #[test]
    fn test_memory_backed_refuses_a_stdlib_counter_without_an_array_or_a_size_member() {
        const COUNTERS: &str = r#"
class Gauge {
    n : i64;
    Gauge() { self.n = 0; }
    pub fn size(self) : i64 { return self.n; }
}
class Seed {
    state : i64;
    data : i64[];
    Seed() { self.state = 0; self.data = new i64[1]; }
    pub fn current(self) : i64 { return self.state; }
}
"#;
        let mut prog = analyze_code(COUNTERS).expect("analyze");
        prog.is_stdlib_build = true;
        let table = LengthTable::build(&prog);
        assert!(
            !table.accessors().is_empty(),
            "the fixture's getters are recognised accessors"
        );
        for class in table.size_fields().keys() {
            assert!(
                !table.is_memory_backed(*class),
                "`Gauge` has no array and `Seed` is not read through `size`"
            );
        }
    }

    /// A container whose size field is written in every spelling a store can
    /// take: through the tracked receiver, through another name that may be the
    /// same object, and through a pointer; plus calls that reach it or not.
    const SPELLINGS: &str = r#"
class Bag {
    pub data : i64[];
    pub len : i64;
    pub cap : i64;
    Bag() {
        self.cap = 8;
        self.len = 0;
        self.data = new i64[8];
    }
    pub fn size(self) : i64 { return self.len; }
    pub fn dropFour(mut self) : void { self.len -= 4; }
    pub fn dropOne(mut self) : void { self.len--; }
    pub fn growTwo(mut self) : void { self.len += 2; }
    pub fn bump(mut self) : void { self.len++; }
    pub fn emptyOther(mut self, mut other : Bag) : void { other.len = 0; }
    pub fn emptyThroughAlias(mut self) : void {
        var o : Bag = self;
        o.len = 0;
    }
    pub fn emptyThroughPointer(mut self) : void {
        unsafe {
            var p = &self.len;
            *p = 0;
        }
    }
    pub fn clearOther(mut self, mut other : Bag) : void { emptied(mut other); }
    pub fn touchOtherCap(mut self, mut other : Bag) : void { capped(mut other); }
    pub fn readOther(mut self, other : Bag) : i64 { return other.len; }
    pub fn callPure(mut self) : i64 { return twice(self.cap); }
}
fn emptied(mut b : Bag) : void { b.len = 0; }
fn capped(mut b : Bag) : void { b.cap = 1; }
fn twice(n : i64) : i64 { return n * 2; }
"#;

    fn spellings() -> (HirProgram, SizeEffects) {
        let prog = analyze_code(SPELLINGS).expect("analyze");
        let effects = size_effects(&prog);
        (prog, effects)
    }

    /// A decrement in either compound spelling shrinks the size. Reddens when
    /// only `self.len = …` is read as a store: `-=` and `--` were then summarised
    /// as non-shrinking, and a caller kept `i < b.size()` across them.
    #[test]
    fn test_size_effect_compound_and_decrement_stores_are_unknown() {
        let (prog, e) = spellings();
        assert_eq!(effect(&prog, &e, "dropFour"), SizeEffect::Unknown);
        assert_eq!(effect(&prog, &e, "dropOne"), SizeEffect::Unknown);
    }

    /// The growing compound spellings are appends of their literal.
    #[test]
    fn test_size_effect_compound_add_and_increment_are_appends() {
        let (prog, e) = spellings();
        assert_eq!(effect(&prog, &e, "growTwo"), SizeEffect::AtLeast(2));
        assert_eq!(effect(&prog, &e, "bump"), SizeEffect::AtLeast(1));
    }

    /// A store into the size through any name but the tracked receiver may be
    /// the same object. Reddens when such a store is skipped as "not the
    /// receiver": the summary then said `self` kept its size while the caller
    /// handed the same container as `other`, or the body emptied an alias.
    #[test]
    fn test_size_effect_store_through_another_name_is_unknown() {
        let (prog, e) = spellings();
        assert_eq!(effect(&prog, &e, "emptyOther"), SizeEffect::Unknown);
        assert_eq!(effect(&prog, &e, "emptyThroughAlias"), SizeEffect::Unknown);
        assert_eq!(
            effect(&prog, &e, "emptyThroughPointer"),
            SizeEffect::Unknown
        );
    }

    /// A call not handed the receiver still reaches it through an alias when it
    /// stores the size's field; one storing only another field, or nothing,
    /// does not. Reddens when an unhanded call is read as harmless whatever it
    /// writes, and when the write summary is ignored altogether.
    #[test]
    fn test_size_effect_unhanded_call_reads_the_callee_write_summary() {
        let (prog, e) = spellings();
        assert_eq!(effect(&prog, &e, "clearOther"), SizeEffect::Unknown);
        assert_eq!(effect(&prog, &e, "touchOtherCap"), SizeEffect::AtLeast(0));
        assert_eq!(effect(&prog, &e, "callPure"), SizeEffect::AtLeast(0));
    }

    /// Reading another instance's size changes nothing.
    #[test]
    fn test_size_effect_read_through_another_name_is_non_shrinking() {
        let (prog, e) = spellings();
        assert_eq!(effect(&prog, &e, "readOther"), SizeEffect::AtLeast(0));
        assert_eq!(effect(&prog, &e, "size"), SizeEffect::AtLeast(0));
    }
}
