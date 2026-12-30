# Shape analyses — arena_usage + ctor_init + loop_shape + main_signature + template_body + hash_key_usage

**What this page covers.** Six small analyses that read a function's or a loop's
shape (the last one, the whole program's) and write one flag or one small payload
onto the HIR. Each section gives the stamp, who writes it, who reads it, and which
way a wrong answer fails.

**Why.** The shape is decided once, in sema, so that codegen can emit the right
block layout, `memset`, or entry signature without re-reading the body.

**How.** Every row is a pure read followed by one stamp; none emits a diagnostic.

```text
arena_usage    ─▶ uses_arena          ─▶ entry-block arena mark + exit rewind
ctor_init      ─▶ ctor_inits_all      ─▶ zero_init ─▶ skip the pre-ctor memset
loop_shape     ─▶ has_outer_continue  ─▶ dedicated update block or folded increment
main_signature ─▶ effective_return    ─▶ the program entry returns an i32 exit code
template_body  ─▶ is_template_body    ─▶ skip emission of uninstantiated templates
hash_key_usage ─▶ uses_hash_key       ─▶ seed draw in the entry prologue
```

| Analysis | Source file (`hir_analyses/`) | Stamps onto | Codegen reader |
|---|---|---|---|
| `arena_usage` | `effects/arena_usage.rs` | `HirFunction::uses_arena`, `HirFunction::uses_arena_finalizers`, `HirProgram::uses_arena` | `read::function::uses_arena`, `read::function::uses_arena_finalizers`, `read::program` |
| `ctor_init` | `memory/ctor_init.rs` | `HirFunction::ctor_inits_all` | read through `zero_init`'s projection, at allocation sites |
| `loop_shape` | `loops/loop_shape.rs` | `HirForOfStmt::has_outer_continue` | `RangeLoopPlan::body_has_outer_continue` |
| `main_signature` | `abi/main_signature.rs` | `HirFunction::effective_return_type` | `functions/return_policy.rs`, the exit chain |
| `template_body` | `dispatch/template_body.rs` | `HirFunction::is_template_body` | `units::emits_a_body` |
| `hash_key_usage` | `effects/hash_key_usage.rs` | `HirProgram::uses_hash_key` | `read::program::needs_hash_seed` |

Schedule (`hir_analyses/schedule.rs`): `arena_usage` precedes `ctor_init`, which
requires `may_throw` (the `nofree` row also requires `arena_usage`); `zero_init` requires `ctor_init`; `loop_shape` has no
dependency; `template_body` runs before every reader of the flag, ahead of
`realloc_idiom`; `main_signature` precedes `tail_expr`; `hash_key_usage` is the
last row.

## `arena_usage.rs`

Detects whether a fn touches a `HirExprKind::ArenaAlloc` anywhere. Stamps
`HirFunction::uses_arena`, and beside it `uses_arena_finalizers` (the body
registers an arena finalizer), so the two answers come from one walk of one body.
A native function gets both `false`. The program-level `HirProgram::uses_arena` is
the join over the functions, and gates the program entry's arena registration.

Codegen reads the flag and emits the entry-block mark and the matching exit
rewind only for concerned fns, so an arena-free fn pays nothing. The finalizer
flag is gated separately: a frame that registers none must not pay the watermark
call.

See [`../../memory/tiers/arena.md`](../../memory/tiers/arena.md).

## `ctor_init.rs`

A read-only analysis (not a diagnostic check): it stamps
`HirFunction::ctor_inits_all` — `true` when every declared field of the
class is unconditionally written at the top level of the constructor
body. It emits no error.

```axle
class Point {
    x : i32, y : i32

    Point(a : i32, b : i32) {
        self.x = a;
        self.y = b;
        // ctor_inits_all = true — both fields written unconditionally
    }
}
```

The flag is the input to `zero_init` (see
[`lowering-stamps.md`](lowering-stamps.md)): a ctor that initialises
all fields lets codegen skip the pre-ctor `memset(self, 0)`. A
conditional or partial write leaves `ctor_inits_all = false`, so the
memset is kept (conservative, never a correctness risk). `zero_init`
must therefore run after `ctor_init`.

Totality is a fixpoint over the constructors: a base constructor is settled
before the derived ones that call it, so the sweep repeats until no flag
changes and a flag only ever goes from `false` to `true`. The credit for a
`super(..)` call is computed in `memory/ctor_base.rs`, which snapshots each
class's field names and base once and holds the `self`-escape test.

What counts, and what keeps the flag `false`:

| Case | Verdict |
|---|---|
| a top-level `self.f = v` in the body statements or in the trailing `body.result` | counts (lowering parks a constructor's final write in `result`) |
| a write inside a branch (`if c { self.x = 1; }`) | does not count |
| a compound write (`self.x += v`) | does not count: it reads the field first, and the memset gave that read its value |
| a write after a `return` / `throw`, at the top level or hidden inside a branch (`if (early) { return; }`) | does not count: the tally stops at the first exit, because the write is skipped on that path |
| a constructor that may throw (`may_throw`) | `false`: a `self.field = <throwing expr>` unwinds before its store lands, so the field and every field the throw skips stay unwritten |
| a derived constructor whose top-level `super(..)` reaches a total base constructor, then writes the remaining fields | counts: the base's fields are credited as written |
| a derived constructor with no `super(..)` call, a conditional or nested one, or one into a base constructor that is not total | `false` |
| a base constructor that hands `self` to anything but a field read or write (a method call, a capture, an argument) | its fields are not credited: an override reached through it could read a derived field before the derived constructor wrote it |
| a class with zero fields | `false` |

**Which way a wrong answer fails.**

| Wrong answer | Cost |
|---|---|
| `false` | a memset is kept: a missed optimisation |
| `true` | the memset is skipped, and the synthesised destructor builds an owned field's teardown on the strength of it (`DropOwnedObject { nullable: true }`) |

With a wrong `true`, an unwritten field holds allocator garbage. The null guard
waves it through, and the teardown frees an address the program never owned.

The two terminator guards in `body_writes_every_field` are the load-bearing point
of the file.

## `loop_shape.rs`

Walks every `for-of` body and stamps a single bool:
`has_outer_continue` (true when the body contains a `continue` whose
target is this loop). The question is `HirBlock::can_continue` of `axle_hir`,
which rides the canonical walk: a `continue` is found wherever a statement can
sit, the arm of a `match` or an operand of a call included. A nested loop
swallows the jumps of its body, and none written in its header. Stored on
`HirForOfStmt.has_outer_continue`.

Codegen consumes the flag in `axle_codegen_lowering/src/loops/range/blocks.rs`, through `RangeLoopPlan::body_has_outer_continue`:
- `has_outer_continue = true`  → emit a dedicated `update_bb` so the
  increment is reachable from a `continue`.
- `has_outer_continue = false` → fold the increment into the body's
  fall-through edge (one fewer BB, friendlier to LLVM).

There is no separate loop-shape side table and no `LoopShape
{ Affine, Strided, RandomAccess, Generic }` classification. Every
loop-shape fact is a field on the loop statement itself, in
`axle_hir::stmt::payloads`:

| Field | Writer | Reader |
|---|---|---|
| `HirForOfStmt::has_outer_continue` | `hir_analyses::loop_shape` (this analysis' single stamp) | the range-loop builder |
| `bounds_prechecks` (on `for-of`, `while` and C-style `for`) | `hir_analyses::loop_bounds_hoist`: the access groups checked once before the loop nest | the loop builders |
| `HirLoopMeta::vectorize_hint` | copied from the AST | `loop_unroll` |
| `HirLoopMeta::arena_per_iteration` | `hir_analyses::loop_arena_scope` | the loop builders |
| `HirLoopMeta::unroll_directive` | `hir_analyses::loop_unroll`, see [`lowering-stamps.md`](lowering-stamps.md) | the latch's `!llvm.loop` metadata |
| `HirLoopMeta::trip_count` (`HirTripCount`) | `hir_analyses::trip_count`, tightened to a ceiling by `range` ([range.md](value-range/range.md)) | the latch's back-edge `!prof` weight |

## `main_signature.rs`

The pass lives at `hir_analyses/abi/main_signature.rs` and applies
`HirFunction::promote_main_signature` (defined on the HIR type, so a codegen test
fixture applies the same rule without sema) to every function. The rule:

| Function | `effective_return_type` |
|---|---|
| a lowered machine (`MachineForm::Resume`) | `I64`, the resume ABI: the pass runs after `machine_lowering`, and promoting back to the logical `T` would declare a type the body does not return |
| the program entry `fn main() : void` | `i32`, returning `0` |
| `fn main() : i32` and every other function | its declared `return_type` |

`fn main(args : string[]) : i32` is not an entry: `hir_checks::main_present`
reports E0001 at the declaration, naming the signature written and pointing
at `std::sys::process` (`argc()` / `argAt(i)`) for the command line.

Needed because the entry's exit hands the OS an exit code
(`functions/return_policy.rs`, the exit chain in `exit/clean.rs`): a `void`
`main` must still produce a well-formed `i32`. The entry is recognised by
`HirFunction::is_program_entry`, a method and not a stamped field, so a fixture
that bypassed sema gets the same answer.

## `template_body.rs`

Stamps `HirFunction::is_template_body` — `true` when a function is a
method (instance / static / ctor / dtor) of an **un-instantiated generic
class template**, i.e. its owning `HirTypeDef::Class` still carries
`type_params` and no `type_args`. Such a body holds unsubstituted
`TypeParam(i)` annotations with no LLVM mapping; `stdlib_class::instantiate`
has already cloned a fully-substituted instance per `Class<T1,…>` site, and
only the instance is reachable. The same holds for a method of an **abstract
instance** — a class applied to a type parameter of the template that names it
(`Wrapper<T>` inside `Box<T>`), which has empty `type_params` and non-empty
`type_args`. `HirProgram::is_open_generic` answers for both shapes.

Codegen reads the flag through `emits_a_body` (`crates/3-codegen/axle_codegen_lowering/src/units.rs`),
which answers `false` for a native declaration, a template body, and a function sema
stamped unreached. A template body is therefore planned into no unit and not
emitted, instead of re-deriving the "is this a template?" fact from the class
shape at emit time — keeping the shape decision in sema (CONV-001). A
fully-instantiated clone has its class carrying `type_args`, so it is stamped
`false` and emitted normally; a free function is never a template body. Runs
after the type table is finalised (instantiation happens during HIR building).

## `effects/hash_key_usage.rs`

Stamps `HirProgram::uses_hash_key` — `true` iff a `hash_key` builtin call
survives anywhere in the final HIR. Codegen's program-entry prologue reads it
(`read::program::needs_hash_seed`) and
emits `builtins::emit_hash_seed_init`, the two
`__axle_stdlib_random_nextI64` draws that fill `@axle_hash_seed_lo` /
`@axle_hash_seed_hi` with the process-random 128-bit hash key. Every
`hash_key` site — the inline SplitMix64 mix for integer / class keys, the
`hashStringSeeded` call for string keys — loads those two globals.

**Why a whole-program scan and not a flip at the lowering site.**

A `hash_key` call reaches the program through two disjoint doors:

1. AST lowering of a user source that spells `hash_key(k)`;
2. instantiation of a stdlib container template (`HashMap<K, V>` /
   `HashSet<T>`), whose body is cloned from `stdlib_meta.bin` by
   `stdlib_class::instantiate` and never crosses the AST lowerer (see
   [`../lowering/stdlib-generic-monomorphisation.md`](../lowering/stdlib-generic-monomorphisation.md)).

A flag flipped at door 1 answers for door 1 only, and door 2 is the one every real
program uses. The analysis instead keys on the property codegen itself dispatches
on (a `HirCallTarget::Builtin` naming `hash_key`). So both doors, and any future
third one, report the same answer.

**Which way conservative runs.** Over-approximating costs one runtime draw and two
stores in the prologue of a program that never hashes.

Under-approximating ships a key of zero:

1. every hash degenerates to the unkeyed public mix (`hash_key(s)` becomes exactly
   `std::text::hashing::hashString(s)`);
2. the HashDoS resistance the containers advertise is gone;
3. an `internal` global that is never stored is a constant to LLVM, so GlobalOpt is
   free to fold the zero into every use.

So the analysis runs **last** in the schedule, after every body-rewriting pass. It
flags a call it sees whether or not that call is reachable.

The unset default is the unsafe direction. `assert_analyses_ran` therefore checks the
bit with a plain `assert!`, with no `cfg(debug_assertions)` gate, so it fires in every
build where it is called.

Guards: `tools/watchdogs/check_hash_seed_before_use.sh` keeps the writer a
whole-program analysis and the analysis scheduled;
`tests/samples/compile_pass/collections/hashmap_seed_is_process_random.axle`
asserts on a running binary that the key is non-zero (it exits 5 when it is
not).

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| A loop-shape classification (`Affine`, `Strided`, `RandomAccess`, `Generic`) | Not built: `loop_shape` stamps only `has_outer_continue` | No consumer planned; a new field on the loop payload if one appears |
| A `main` that takes `args : string[]` | Refused by `hir_checks::main_present` (E0001); command-line arguments come from `std::sys::process` | Not wired into the entry signature by design |
| A `hash_key` or `ArenaAlloc` in dead code | Counted: neither analysis has a reachability model, so the flag is set anyway | Over-approximation is the safe direction; a reachability pass would be needed to refine it |

## See also

- [`../../memory/tiers/arena.md`](../../memory/tiers/arena.md)
- [`lowering-stamps.md`](lowering-stamps.md) — `loop_unroll`, `loop_arena_scope`, …
- [`../../codegen/lowering/control-flow.md`](../../codegen/lowering/control-flow.md) — the program entry and loop lowering
