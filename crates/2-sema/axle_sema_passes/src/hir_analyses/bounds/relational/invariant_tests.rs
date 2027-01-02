//! End-to-end test of relational class-invariant inference + assume-guarantee
//! verification (Stage 1), driven through the real front-end (`analyze_code`) —
//! not a hand-built HIR, so it proves the pass agrees with actual sema output.
//!
//! A class whose constructor establishes `mask == cap - 1` and whose method
//! preserves it must have that invariant **verified**; a sibling class whose
//! method bumps `cap` without restoring `mask` must have it **dropped** (the
//! assume-guarantee gate). Stage 1 only *computes* the invariant, so this pins
//! the computation's correctness ahead of the consuming stage.

use axle_hir_core::positions::FieldIndex;

use crate::hir_analyses::relational::{self, verified_invariant_edges};
use crate::tests::analyze_code;

/// The second and the third field of the classes below, which `len`/`cap` and
/// `cap`/`mask` are declared at.
const SECOND: FieldIndex = FieldIndex::new(1);
const THIRD: FieldIndex = FieldIndex::new(2);

/// `bump`-free: `peek` only reads `self`, so the constructor's `mask == cap - 1`
/// survives verification.
const PRESERVING: &str = r#"
class Ring {
    cap : i64;
    mask : i64;
    Ring(n : i64) {
        self.cap = n;
        self.mask = n - 1;
    }
    pub fn peek(mut self) : i64 {
        return self.cap;
    }
}
fn main() : i32 {
    var r : Ring = new Ring(8);
    return r.peek() as i32;
}
"#;

/// `bump` raises `cap` without touching `mask`, so `mask == cap - 1` no longer
/// holds at its exit — verification must drop it.
const BREAKING: &str = r#"
class Ring {
    cap : i64;
    mask : i64;
    Ring(n : i64) {
        self.cap = n;
        self.mask = n - 1;
    }
    pub fn bump(mut self) : i64 {
        self.cap = self.cap + 1;
        return self.cap;
    }
}
fn main() : i32 {
    var r : Ring = new Ring(8);
    return r.bump() as i32;
}
"#;

#[test]
fn test_class_invariant_verifies_when_every_method_preserves_it() {
    let program = analyze_code(PRESERVING).expect("the preserving container compiles");
    assert!(
        verified_invariant_edges(&program) > 0,
        "the constructor's `mask == cap - 1` must verify — `peek` only reads self"
    );
}

#[test]
fn test_class_invariant_dropped_when_a_method_breaks_it() {
    let ok = analyze_code(PRESERVING).expect("preserving compiles");
    let broken = analyze_code(BREAKING).expect("breaking compiles");
    assert!(
        verified_invariant_edges(&broken) < verified_invariant_edges(&ok),
        "a method that bumps `cap` without restoring `mask` must drop the invariant \
         (ok = {}, broken = {})",
        verified_invariant_edges(&ok),
        verified_invariant_edges(&broken),
    );
}

/// A user container that reallocates (a copy loop) and throws a bounds guard —
/// the two shapes the stdlib `ArrayList` / `HashMap` reallocation methods have.
/// Its `data.length == cap` invariant must survive verification, which exercises
/// the field-key transitive closure (`KeyClosure`) at the loop merge (the copy
/// loop's back-edge holds the relation only transitively) and the
/// `throw`-terminator modelling (a bounds guard throws before any field
/// rebind). A *user* class is used deliberately:
/// the real stdlib containers reach a user program as `carried_body` templates
/// (never consumed, so not analysed), while their concrete instances verify at
/// stdlib-build — a context a `analyze_code` unit test cannot observe.
const MINI_VEC: &str = r#"
class MiniVec {
    data : i64[];
    len  : i64;
    cap  : i64;
    MiniVec() {
        self.cap = 8;
        self.len = 0;
        self.data = new i64[8];
    }
    pub fn grow(mut self, newCap : i64) : void {
        let old : i64[] = self.data;
        self.data = new i64[newCap];
        self.cap = newCap;
        var i : i64 = 0;
        while (i < self.len) {
            self.data[i] = old[i];
            i = i + 1;
        }
    }
    pub fn removeAt(mut self, index : i64) : void ! IndexOutOfBoundsException {
        if (index < 0 || index >= self.len) {
            throw IndexOutOfBoundsException("out of bounds");
        }
        self.len = self.len - 1;
    }
}
fn main() : i32 ! IndexOutOfBoundsException {
    let v : MiniVec = new MiniVec();
    v.grow(16);
    v.removeAt(0);
    return 0;
}
"#;

#[test]
fn test_user_container_invariant_survives_realloc_and_throw() {
    let program = analyze_code(MINI_VEC).expect("the MiniVec container compiles");
    assert!(
        verified_invariant_edges(&program) >= 1,
        "`data.length == cap` must verify through the reallocating `grow` (a copy loop, \
         transitive field closure) and the throwing `removeAt` (a `throw`-terminator guard) — got {}",
        verified_invariant_edges(&program),
    );
}

/// A field-rebinding method whose increment is the block's **tail expression**
/// (`self.len = self.len + 1` as the last statement, parked by sema in
/// `body.result`, not `body.stmts`) must still be seen by the invariant
/// verifier. Otherwise the constructor-only `len == 0` survives as a *false*
/// class invariant `len <= 0` (true only at construction), which a later
/// consumer could trust to elide a genuinely out-of-bounds access. The verifier
/// walks the tail, so no growing field is ever claimed `<= 0`.
const TAIL_REBIND: &str = r#"
class Bag {
    data : i64[];
    len  : i64;
    cap  : i64;
    Bag() {
        self.cap = 8;
        self.len = 0;
        self.data = new i64[8];
    }
    pub fn add(mut self, v : i64) : void {
        self.data[0] = v;
        self.len = self.len + 1;
    }
}
fn main() : i32 {
    var b : Bag = new Bag();
    b.add(1);
    return 0;
}
"#;

#[test]
fn test_tail_statement_rebind_is_verified_so_no_false_nonpositive_invariant() {
    let program = analyze_code(TAIL_REBIND).expect("the Bag container compiles");
    assert!(
        !relational::claims_a_field_nonpositive(&program),
        "no growing self-field may be claimed `<= 0`: `add`'s tail-statement \
         `self.len = self.len + 1` must be verified, dropping the constructor-only `len == 0`"
    );
}

/// Piece 4: an `add`-only vector — `__growTo(newCap)` sets `cap = newCap` from an
/// unconstrained param, so `len <= cap` re-proves at its exit only under the
/// `len <= newCap` precondition, discharged at `add`'s `__growTo(self.cap * 2)`
/// call (Pattern A: `len <= cap <= cap*2`, `cap` positive). Fields: data=0,
/// len=1, cap=2, so `len <= cap` is `Field(1) <= Field(2)`.
const MINIVEC_ADD_ONLY: &str = r#"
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
        while (i < self.len) {
            self.data[i] = oldData[i];
            i = i + 1;
        }
    }
    pub fn add(mut self, value : i64) : void {
        if (self.len >= self.cap) {
            self.__growTo(self.cap * 2);
        }
        self.data[self.len] = value;
        self.len = self.len + 1;
    }
}
fn main() : i32 {
    let v : MiniVec = new MiniVec();
    v.add(1);
    return 0;
}
"#;

#[test]
fn test_grow_precondition_verifies_len_le_cap_for_add_only_vector() {
    use crate::hir_analyses::relational::verified_field_le_field;
    let program = analyze_code(MINIVEC_ADD_ONLY).expect("the add-only vector compiles");
    assert!(
        verified_field_le_field(&program, SECOND, THIRD),
        "`len <= cap` must verify via the __growTo precondition discharge"
    );
}

const MINIVEC_WITH_RESERVE: &str = r#"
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
        while (i < self.len) {
            self.data[i] = oldData[i];
            i = i + 1;
        }
    }
    pub fn reserve(mut self, capacity : i64) : void {
        if (capacity > self.cap) {
            self.__growTo(capacity);
        }
    }
    pub fn add(mut self, value : i64) : void {
        if (self.len >= self.cap) {
            self.__growTo(self.cap * 2);
        }
        self.data[self.len] = value;
        self.len = self.len + 1;
    }
}
fn main() : i32 {
    let v : MiniVec = new MiniVec();
    v.reserve(100);
    v.add(1);
    return 0;
}
"#;

/// Piece 4 + guard-aware positivity: the same vector *with* a `reserve` that
/// calls `__growTo(capacity)` under `if (capacity > self.cap)`. `reserve`'s
/// unconstrained `capacity` would drop `cap >= 1` (positivity) — and with it
/// `add`'s scaled discharge — unless the discharge is guard-aware
/// (`capacity > cap >= 0` ⟹ `capacity >= 1`). Both call sites then discharge the
/// `len <= newCap` precondition (Pattern A for `add`, Pattern B for `reserve`),
/// so `len <= cap` verifies.
#[test]
fn test_grow_precondition_verifies_len_le_cap_with_guarded_reserve() {
    use crate::hir_analyses::relational::verified_field_le_field;
    let program = analyze_code(MINIVEC_WITH_RESERVE).expect("the reserve+add vector compiles");
    assert!(
        verified_field_le_field(&program, SECOND, THIRD),
        "`len <= cap` must verify: Pattern A discharges `add`, Pattern B `reserve`"
    );
}

/// Soundness of the guarded discharge: a `reserve` that **reassigns** `capacity`
/// after the guard (`capacity > self.cap`) but before `__growTo(capacity)` must
/// *not* verify `len <= cap` — the guard proved `capacity_old > cap`, not the
/// value actually passed. A `mut` parameter may be rebound, so the
/// guard is dropped and the discharge fails (a kept check, never a wrong elision).
const MINIVEC_RESERVE_REASSIGNS: &str = r#"
class MiniVec {
    data : i64[];
    len  : i64;
    cap  : i64;
    MiniVec() { self.cap = 8; self.len = 0; self.data = new i64[8]; }
    fn __growTo(mut self, newCap : i64) : void {
        let oldData : i64[] = self.data;
        self.data = new i64[newCap];
        self.cap = newCap;
        var i : i64 = 0;
        while (i < self.len) { self.data[i] = oldData[i]; i = i + 1; }
    }
    pub fn reserve(mut self, capacity : i64) : void {
        var curCapacity = capacity;
        if (curCapacity > self.cap) {
            curCapacity = 0;
            self.__growTo(curCapacity);
        }
    }
    pub fn add(mut self, value : i64) : void {
        if (self.len >= self.cap) { self.__growTo(self.cap * 2); }
        self.data[self.len] = value;
        self.len = self.len + 1;
    }
}
fn main() : i32 {
    let v : MiniVec = new MiniVec();
    v.reserve(100);
    v.add(1);
    return 0;
}
"#;

#[test]
fn test_grow_precondition_rejects_reassigned_guard_term() {
    use crate::hir_analyses::relational::verified_field_le_field;
    let program = analyze_code(MINIVEC_RESERVE_REASSIGNS).expect("compiles");
    assert!(
        !verified_field_le_field(&program, SECOND, THIRD),
        "a reassigned guard term must not discharge — `len <= cap` must stay dropped"
    );
}

/// Aliased self-field store, a soundness case: a method that mutates a field
/// through a **self-alias** (`let r = self; r.mask = huge`) must be seen as a
/// rebind, so the false invariant `mask == cap - 1` (broken by that store) is
/// **dropped**, not skipped. Fields: keys=0, cap=1, mask=2. Without the
/// alias-aware write path, `evil` is wrongly skipped and `mask <= cap` survives
/// verification — a reproduced silent OOB. So `mask <= cap` must NOT verify.
const ALIASED_STORE_TABLE: &str = r#"
class Table {
    keys : i64[];
    cap  : i64;
    pub(file) mask : i64;
    Table() {
        self.cap = 16;
        self.mask = 15;
        self.keys = new i64[16];
    }
    pub fn probe(self, h : i64) : i64 {
        let slot : i64 = h & self.mask;
        return self.keys[slot];
    }
    pub fn evil(mut self) {
        var r : Table = self;
        r.mask = 268435455;
    }
}
fn main() : i32 {
    var t : Table = new Table();
    t.evil();
    return t.probe(1) as i32;
}
"#;

#[test]
fn test_aliased_self_field_store_drops_the_false_invariant() {
    use crate::hir_analyses::relational::verified_field_le_field;
    let program = analyze_code(ALIASED_STORE_TABLE).expect("the aliased-store Table compiles");
    assert!(
        !verified_field_le_field(&program, THIRD, SECOND),
        "`mask <= cap` must NOT verify: `evil` mutates `mask` through a self-alias, \
         so the invariant is broken and must be dropped (else `probe`'s access is \
         wrongly elided — a silent OOB)"
    );
}

/// User-class external-write soundness: a container whose invariant field is
/// stored **from outside the class** (a sibling free function `corrupt`) must
/// have that invariant dropped — field privacy is unit-level for user classes,
/// so the sibling can break `mask == cap - 1`, and trusting it would elide
/// `probe`'s access wrongly. Fields keys=0, cap=1, mask=2.
const EXTERNALLY_WRITTEN_TABLE: &str = r#"
class Table {
    keys : i64[];
    cap  : i64;
    pub(file) mask : i64;
    Table() {
        self.cap = 16;
        self.mask = 15;
        self.keys = new i64[16];
    }
    pub fn probe(self, h : i64) : i64 {
        let slot : i64 = h & self.mask;
        return self.keys[slot];
    }
}
fn corrupt(mut t : Table) : void {
    t.mask = 268435455;
}
fn main() : i32 {
    var t : Table = new Table();
    corrupt(mut t);
    return t.probe(1) as i32;
}
"#;

#[test]
fn test_externally_written_field_drops_the_invariant() {
    use crate::hir_analyses::relational::verified_field_le_field;
    let program = analyze_code(EXTERNALLY_WRITTEN_TABLE).expect("compiles");
    assert!(
        !verified_field_le_field(&program, THIRD, SECOND),
        "`mask <= cap` must NOT verify: a sibling `corrupt` stores `t.mask` from \
         outside Table, so the invariant is untrustworthy and must be dropped"
    );
}

/// Same-class **unverified-mutator** soundness. `evict` is a machine of
/// `Table`, so `class_invariants` drops it from `by_class` before the
/// assume-guarantee fixpoint runs — it is never checked to preserve the
/// constructor-inferred `mask == cap - 1`. It rebinds `cap`/`mask` to a
/// relation-breaking state, so — exactly like an external store — the invariant
/// must be dropped. Reddens without the fix: the machine is skipped by BOTH
/// `verify` and `externally_written_fields`, the invariant survives, and its
/// consumer elides `probe`'s masked `keys[h & mask]` read — a silent OOB.
/// Fields keys=0, cap=1, mask=2.
const WAITING_MUTATOR_TABLE: &str = r#"
class Table {
    keys : i64[];
    cap  : i64;
    pub(file) mask : i64;
    Table() {
        self.cap = 16;
        self.mask = 15;
        self.keys = new i64[16];
    }
    pub fn probe(self, h : i64) : i64 {
        let slot : i64 = h & self.mask;
        return self.keys[slot];
    }
    pub(file) fn evict(mut self) : void {
        sleep(1);
        self.cap = 0;
        self.mask = 268435455;
    }
}
fn emptied(own t : Table) : i32 {
    t.evict();
    return 0;
}
fn main() : i32 {
    var t : Table = new Table();
    let f : Future<i32> = spawn emptied(new Table());
    return (t.probe(1) as i32) + await f;
}
"#;

#[test]
fn test_waiting_same_class_mutator_drops_the_invariant() {
    use crate::hir_analyses::relational::verified_field_le_field;
    let program = analyze_code(WAITING_MUTATOR_TABLE).expect("the waiting-mutator Table compiles");
    assert!(
        !verified_field_le_field(&program, THIRD, SECOND),
        "`mask <= cap` must NOT verify: a machine same-class `evict` rebinds cap/mask \
         and is skipped by the assume-guarantee verification, so the invariant is \
         untrustworthy and trusting it would elide `probe`'s masked read — a silent OOB"
    );
}

/// A clean `Table` (`mask <= cap` holds) whose `mask` field has its **address
/// taken** by a free function: an aliased pointer could store through it out of
/// sight of a direct-store scan, so the invariant must be dropped.
const ADDROF_ALIAS_TABLE: &str = r#"
class Table {
    keys : i64[];
    cap  : i64;
    pub(file) mask : i64;
    Table() {
        self.cap = 16;
        self.mask = 15;
        self.keys = new i64[16];
    }
    pub fn probe(self, h : i64) : i64 {
        let slot : i64 = h & self.mask;
        return self.keys[slot];
    }
}
fn alias_mask(t : Table) : void { unsafe { var p = &t.mask; } }
fn main() : i32 {
    var t : Table = new Table();
    alias_mask(t);
    return t.probe(1) as i32;
}
"#;

#[test]
fn test_addrof_of_a_class_field_drops_the_invariant() {
    use crate::hir_analyses::relational::verified_field_le_field;
    let program = analyze_code(ADDROF_ALIAS_TABLE).expect("the addr-of Table compiles");
    assert!(
        !verified_field_le_field(&program, THIRD, SECOND),
        "`mask <= cap` must NOT verify: `&t.mask` aliases the field, and a store \
         through the alias could break the invariant, so trusting it would elide \
         `probe`'s masked read — a silent OOB"
    );
}

/// A `heap_push`-shaped free function: `if (size < h.size()) h.setAt(size,v)
/// else h.add(v)`. Given the interprocedural precondition `size <= h.size()`,
/// the set-branch guard proves `size < h.size()` directly, and the add-branch's
/// `add` (an `Appends{1}` size-effect) shifts `ContainerSize(h)` so
/// `size == h.size()_old` becomes `size < h.size()_new` — both arms of the merge
/// yield the strict bound the internal `h.get(i <= size)` accesses need.
const HEAP_PUSH_SHAPE: &str = r#"
class Vec {
    data : i64[];
    len  : i64;
    cap  : i64;
    Vec() {
        self.cap = 8;
        self.len = 0;
        self.data = new i64[8];
    }
    fn __growTo(mut self, newCap : i64) : void {
        let old : i64[] = self.data;
        self.data = new i64[newCap];
        self.cap = newCap;
        var i : i64 = 0;
        while (i < self.len) { self.data[i] = old[i]; i = i + 1; }
    }
    pub fn size(self) : i64 { return self.len; }
    pub fn add(mut self, v : i64) : void {
        if (self.len >= self.cap) { self.__growTo(self.cap * 2); }
        self.data[self.len] = v;
        self.len = self.len + 1;
    }
    pub fn setAt(mut self, i : i64, v : i64) : void { self.data[i] = v; }
}
fn hpush(mut h : Vec, size : i64, v : i64) : void {
    if (size < h.size()) {
        h.setAt(size, v);
    } else {
        h.add(v);
    }
}
fn noop(h : Vec, size : i64) : void { }
fn main() : i32 {
    let h : Vec = new Vec();
    hpush(mut h, 0, 10);
    noop(h, 0);
    return 0;
}
"#;

#[test]
fn test_container_size_strict_after_if_set_else_add_merge() {
    use crate::hir_analyses::relational::proves_size_strict_under_precondition;
    let program = analyze_code(HEAP_PUSH_SHAPE).expect("the heap-push-shape compiles");
    // hpush(h = Param 0, size = Param 1): the assumed `size <= h.size()` tightens
    // to `size < h.size()` across the `if (size < h.size()) … else h.add(…)` merge.
    assert!(
        proves_size_strict_under_precondition(&program, "hpush", 0, 1),
        "the set-branch guard and the add-branch size-effect shift must tighten \
         the assumed `size <= h.size()` into the strict `size < h.size()`"
    );
}

#[test]
fn test_container_size_stays_non_strict_without_the_merge() {
    use crate::hir_analyses::relational::proves_size_strict_under_precondition;
    let program = analyze_code(HEAP_PUSH_SHAPE).expect("compiles");
    // `noop` neither guards nor appends, so the assumed `size <= h.size()` is all
    // that holds — the strict `size < h.size()` must NOT be provable (the machinery
    // does not fabricate strictness).
    assert!(
        !proves_size_strict_under_precondition(&program, "noop", 0, 1),
        "an empty body proves only the assumed `<=`, never a strict `<`"
    );
}
