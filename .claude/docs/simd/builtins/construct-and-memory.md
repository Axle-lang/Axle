# Construct and memory operations

This page covers the four operations that construct vectors or move them to/from memory: `Splat`, `LiteralConstruct`, `Load`, `Store`.

## `Splat` — `Tx<L>.splat(v)`

Broadcast a single scalar to every lane.

- **Arity**: 1.
- **Args**: `(v : elem)` — sema checks via `type_matches_scalar`; mismatch fires **E0716**.
- **Sema**: `vector_builtins/splat.rs::build_splat`.
- **Codegen**: `vector_builtins/splat.rs::lower_splat`:
  1. `insertelement undef, v, i32 0` → 1-lane scratch;
  2. `shufflevector scratch, undef, <lanes x i32> zeroinitializer` → broadcast.
  - LLVM lowers the shuffle to the host's broadcast instruction
    (`vbroadcastss` on AVX, `dup` on NEON, `pshufd` on SSE2, …).

## `LiteralConstruct` — `Tx<L>(v0, v1, …, v{L-1})`

Bare type-name constructor; not a method.

- **Arity**: exactly `lanes`. Mismatch fires **E0717** (`vector_literal_lane_mismatch`).
- **Args**: each `v_i : elem` — per-arg `type_matches_scalar`; per-mismatch **E0716**.
- **Sema**: `vector_builtins/splat.rs::build_literal_construct` (reached from `try_vector_construct`).
- **Codegen**: `vector_builtins/splat.rs::lower_literal_construct` — chained `insertelement undef, v_i, i32 i` over each lane.

## `Load` — `Tx<L>.load(buf, i)`

Typed `<L x elem>` load at `&buf[i]`, aligned to the **element**.

- **Arity**: 2.
- **Args**: `(buf : elem[] | elem[N], i : integer)`. `check_array_buf_arg` peels indexable types and checks the element type (E0716 on mismatch); `check_integer_index_arg` accepts any integer width (codegen widens to `i64` via `compute_index_gep`).
- **Sema**: `vector_builtins/memory.rs::build_load`.
- **Codegen**: `vector_builtins/memory.rs::lower_load`:
  1. `compute_index_gep` (the same helper scalar `buf[i]` uses) — handles static and dynamic arrays uniformly;
  2. `load <L x elem>, ptr %gep`;
  3. `inst.set_alignment(elem_align_bytes(elem))` — sema pins `buf` to
     `elem[]` / `elem[N]` for the lane's own element type, and `i` is a
     free element index, so the address is `base + i·sizeof(elem)` and its
     guaranteed alignment is `gcd(align(base), sizeof(elem))` = the element
     alignment (every backing tier aligns the base to at least the element).
     Claiming the *vector*'s alignment would be unsound for an arbitrary
     `i`; claiming `1` is sound but false — it asserts the address may be
     odd, which a strict-align target has to legalise against. The number
     is `array::layout::elem_align_bytes`, the same one `attach_alloc_align`
     stamped on the allocation, so the access can never claim more than the
     buffer promised. An `i8x16` load over the SwissTable's `i8[]` control
     bytes therefore still reads `align 1`, by the formula rather than a
     carve-out.

## `Store` — `v.store(buf, i)`

Typed `<L x elem>` store at `&buf[i]`, aligned to the **element**. Result is `Unit`.

- **Arity**: 3.
- **Args**: `(buf : elem[] | elem[N], i : integer, v : Vec<elem, lanes>)`. Same buf/idx checks as `Load`; `v` validated via `shape.matches_vec`.
- **Sema**: validated inline in `vector_builtins/mod.rs::dispatch_vec_instance` (args assembled as `[buf, idx, v]`). `VectorOp::has_side_effect() == true` — codegen will NOT treat the call as side-effect-free.
- **Codegen**: `vector_builtins/memory.rs::lower_store`:
  1. `compute_index_gep`;
  2. `store <L x elem> %v, ptr %gep`;
  3. `inst.set_alignment(elem_align_bytes(elem))` — see `Load`;
  4. Returns `i8 0` (the canonical `Unit` value) so value-flow stays uniform with scalar statements.

## Dispatch and receiver conventions

Producers (`Splat`, `LiteralConstruct`, `Load`) and `Store` all route through the **type-name receiver** form:
- `Splat` and `Load` take the **vector type name** as the receiver.
- `LiteralConstruct` is a bare constructor, not a method.
- `Store` is an instance method (`v.store(…)`).

The type-name spelling of an instance op is rejected with **E0714** (`vector_op_needs_instance_receiver`).

## See also

- [`../vec-types.md`](../vec-types.md) — supported `(elem, lanes)` shapes
- [`../cpu-dispatch.md`](../cpu-dispatch.md) — runtime trampoline for `Load`/`Store` on unsupported shapes
