# Shape analyses — arena_usage + ctor_init + loop_shape + main_signature + template_body + hash_key_usage

Six grouped analyses producing structural facts about a function or, for the
last one, about the program as a whole.

**What.** Each analysis reads a function's or a loop's shape and writes one flag or
one small payload onto the HIR. **Why.** The shape is decided once, in sema, so that
codegen can emit the right block layout, `memset`, or entry signature without
re-reading the body. **How.** Every row is a pure read followed by one stamp; none
emits a diagnostic.

```text
arena_usage ─▶ uses_arena          ─▶ axle_arena_reset() at return
ctor_init   ─▶ ctor_inits_all      ─▶ zero_init (skip memset)
loop_shape  ─▶ has_outer_continue  ─▶ dedicated update block or folded increment
main_signature ─▶ promoted main    ─▶ __main wrapper expects i32
template_body  ─▶ is_template_body ─▶ skip emission of uninstantiated templates
hash_key_usage ─▶ uses_hash_key    ─▶ seed draw in main prologue
```

| Analysis | Stamps onto | Effect | Codegen use |
|---|---|---|---|
| `arena_usage` | `HirFunction::uses_arena` | Detects `ArenaAlloc` anywhere in body | Emit `axle_arena_reset()` only when needed |
| `ctor_init` | `HirFunction::ctor_inits_all` | `true` when all fields unconditionally written at top level | Input to `zero_init`: skip `memset(self, 0)` |
| `loop_shape` | `HirForOfStmt.has_outer_continue` | `true` when body contains `continue` targeting this loop | `true` ⇒ dedicated `update_bb`; `false` ⇒ fold increment |
| `main_signature` | (transforms `main` function) | Promote `fn main() : void` to `fn main() : i32` returning 0 | Codegen `main` wrapper expects `i32` return |
| `template_body` | `HirFunction::is_template_body` | `true` for methods of un-instantiated generic templates | Skip body emission (already instantiated per site) |
| `hash_key_usage` | `HirProgram::uses_hash_key` | `true` iff any `hash_key` builtin survives in final HIR | Emit `__axle_stdlib_random_nextI64` seed init in `main` prologue |

## `arena_usage.rs`

Detects whether a fn touches a `HirExprKind::ArenaAlloc` anywhere. Stamps `HirFunction::uses_arena`. Codegen reads the flag and emits `axle_arena_reset()` at return only for concerned fns — zero cost for arena-free fns.

See [`../../memory/tiers/arena.md`](../../memory/tiers/arena.md).

## `ctor_init.rs`

A read-only analysis (not a diagnostic check): it stamps
`HirFunction::ctor_inits_all` — `true` when every declared field of the
class is unconditionally written at the top level of the constructor
body. It emits no error.

```axle
class Point {
    x : i32, y : i32

    constructor(a : i32, b : i32) {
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

A constructor that may throw (`may_throw`) also stays `false`: a
`self.field = <throwing expr>` unwinds before its store lands, so the
field and every field the throw skips stay unwritten.

Only a write that *dominates* the constructor's exit counts. The tally
stops at the first `return` / `throw` — whether it sits at the top level
or hidden inside a branch (`if (early) { return; }`) — because a field
written after an early exit is skipped on that path, and counting it
would drop the memset the early-exit path still needs. So a constructor
whose last `self.f = v` follows a conditional early return stays
`false`.

## `loop_shape.rs`

Walks every `for-of` body and stamps a single bool:
`has_outer_continue` (true when the body contains a `continue` whose
target is this loop, traversing nested `if` / `try` but
**not** nested loops). Stored on `HirForOfStmt.has_outer_continue`.

Codegen consumes the flag in `hir_codegen/loops/range/blocks.rs`, through `RangeLoopPlan::body_has_outer_continue`:
- `has_outer_continue = true`  → emit a dedicated `update_bb` so the
  increment is reachable from a `continue`.
- `has_outer_continue = false` → fold the increment into the body's
  fall-through edge (one fewer BB, friendlier to LLVM).

There is no separate loop-shape side table and no `LoopShape
{ Affine, Strided, RandomAccess, Generic }` classification. Every
loop-shape fact is a field on the loop statement itself, in
`axle_hir::stmt::payloads`:

- `HirForOfStmt::has_outer_continue` — this analysis' single stamp.
- `bounds_prechecks` (on `for-of`, `while` and C-style `for`) — the access
  groups checked once before the loop nest (`hir_analyses::loop_bounds_hoist`).
- `HirLoopMeta` (`.meta` on every loop payload) — `vectorize_hint`
  (copied from the AST), `arena_per_iteration`
  (`hir_analyses::loop_arena_scope`), `unroll_directive`
  (`hir_analyses::loop_unroll`, see
  [`lowering-stamps.md`](lowering-stamps.md)), and `trip_count`
  (`HirTripCount`, from `hir_analyses::trip_count`).

Codegen reads each field where it needs it: the unroll variant and
the trip count at the latch, as `!llvm.loop` metadata and the
back-edge `!prof` weight.

## `main_signature.rs`

The pass lives at `hir_analyses/abi/main_signature.rs` and applies
`HirFunction::promote_main_signature` (defined on the HIR type) to every function.
The rule itself:
- `fn main() : void` → promoted to `fn main() : i32` returning `0`
- `fn main() : i32` → left as-is
- `fn main(args : string[]) : i32` → not an entry: `hir_checks::main_present`
  reports E0001 at the declaration, naming the signature written and pointing
  at `std::sys::process` (`argc()` / `argAt(i)`) for the command line

Needed because codegen emits an `__main` wrapper that calls `main` and returns an exit code to the OS.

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
`type_args`, so `HirProgram::class_is_abstract_instance` decides it rather than
the shape above.

Codegen reads the flag through `emits_a_body` (`crates/3-codegen/axle_codegen/src/units.rs`,
`!f.is_native && !f.is_template_body`), so a template body is planned into no unit and
not emitted, instead of re-deriving the "is this a template?" fact from the class
shape at emit time — keeping the shape decision in sema (CONV-001). A fully-instantiated clone has its
class carrying `type_args`, so it is stamped `false` and emitted normally;
a free function is never a template body. Runs after the type table is
finalised (instantiation happens during HIR building).

## `effects/hash_key_usage.rs`

Stamps `HirProgram::uses_hash_key` — `true` iff a `hash_key` builtin call
survives anywhere in the final HIR. Codegen's `main` prologue reads it and
emits `builtins::emit_hash_seed_init`, the two
`__axle_stdlib_random_nextI64` draws that fill `@axle_hash_seed_lo` /
`@axle_hash_seed_hi` with the process-random 128-bit hash key. Every
`hash_key` site — the inline SplitMix64 mix for integer / class keys, the
`hashStringSeeded` call for string keys — loads those two globals.

**Why a whole-program scan and not a flip at the lowering site.** A
`hash_key` call reaches the program through two disjoint doors:

1. AST lowering of a user source that spells `hash_key(k)`;
2. instantiation of a stdlib container template (`HashMap<K, V>` /
   `HashSet<T>`), whose body is cloned from `stdlib_meta.bin` by
   `stdlib_class::instantiate` and never crosses the AST lowerer (see
   [`../lowering/stdlib-generic-monomorphisation.md`](../lowering/stdlib-generic-monomorphisation.md)).

A flag flipped at door 1 answers for door 1 only — and door 2 is the one
every real program uses. The analysis instead keys on the property codegen
itself dispatches on (a `HirCallTarget::Builtin` naming `hash_key`), so both
doors, and any future third one, report the same answer.

**Which way conservative runs.** Over-approximating costs one runtime draw
and two stores in the prologue of a program that never hashes.
Under-approximating ships a key of zero: every hash degenerates to the
unkeyed public mix (`hash_key(s)` becomes exactly
`std::text::hashing::hashString(s)`), the HashDoS resistance the containers
advertise is gone, and — an `internal` global that is never stored being a
constant to LLVM — GlobalOpt is free to fold the zero into every use. So the
analysis runs **last** in the schedule, after every body-rewriting pass, and
flags a call it sees whether or not that call is reachable. The unset default
is the unsafe direction, so `assert_analyses_ran` checks the bit with a plain
`assert!`, with no `cfg(debug_assertions)` gate, so it fires in every build
where it is called.

Guards: `tools/watchdogs/check_hash_seed_before_use.sh` keeps the writer a
whole-program analysis and the analysis scheduled;
`tests/samples/compile_pass/collections/hashmap_seed_is_process_random.axle`
asserts on a running binary that the key is non-zero (it exits 5 when it is
not).

## See also

- [`../../memory/tiers/arena.md`](../../memory/tiers/arena.md)
- [`lowering-stamps.md`](lowering-stamps.md) — `loop_unroll`, `loop_arena_scope`, …
- [`../../codegen/lowering/control-flow.md`](../../codegen/lowering/control-flow.md) — main wrapper

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| A loop-shape classification (`Affine`, `Strided`, `RandomAccess`, `Generic`) | Not built: `loop_shape` stamps only `has_outer_continue` | No consumer planned; a new field on the loop payload if one appears |
| A `main` that takes `args : string[]` | Refused by `hir_checks::main_present` (E0001); command-line arguments come from `std::sys::process` | Not wired into the entry signature by design |
| A `hash_key` or `ArenaAlloc` in dead code | Counted: neither analysis has a reachability model, so the flag is set anyway | Over-approximation is the safe direction; a reachability pass would be needed to refine it |
