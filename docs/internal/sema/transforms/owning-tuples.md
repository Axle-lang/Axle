# `owning_tuples` — a tuple that owns something becomes a struct

**What.** Rewrites every tuple that holds an object, an array, a `Shared` handle or
another resource into a struct with the same parts.

**Why.** Only a struct's parts have a name the ownership rules know. A tuple's parts
have none, so nobody released them.

**How to read it.** The rewrite first, then which tuples it takes, then what is left.

| Item | Where |
|---|---|
| Pass | `crates/2-sema/axle_sema_passes/src/hir_passes/memory/owning_tuples.rs` |
| Question "does this tuple own something?" | `HirProgram::tuple_owns_a_resource`, in `crates/0-base/axle_hir/src/program/model/value_types/owned_resource.rs` |
| Structs made here | `HirProgram::tuple_structs` |
| Row | the first of the pre-check table, tier `Lower`, only when code is emitted |

## The rewrite

```text
 written                                 after the pass
 ─────────────────────────────           ──────────────────────────────────────
                                         struct (Node, i32) { 0: Node, 1: i32 }

 fn pair(n) : (Node, i32)                fn pair(n) : User((Node, i32))
   TupleInit [ new Node(n), 4 ]    ──►     StructInit { 0: new Node(n), 1: 4 }

 t.0.v                                   Field(Field(t, 0), v)
   TupleAccess { base: t, index: 0 }
```

The layout does not change: a tuple and a struct both hold their parts inline, in
order.

```text
 lowered program ─► owning_tuples ─► synth_destructors ─► … ─► drop_insertion
                         │                  │                       │
                         │                  │                       └ releases t at its exits
                         │                  └ writes what one struct releases
                         └ no owning tuple is left from here on
```

Each rule about a struct then holds for the tuple, and none of them has a tuple case:
the release at an exit, the part given away, the displaced field, the result of a task
or of a thread, the slot of an array.

## Which tuples

| Tuple | Rewritten | Why |
|---|---|---|
| `(Node, i32)`, `(i32[], i32)`, `(Shared<Node>, i32)` | yes | it owns a part |
| `((Node, i32), i32)` | yes, both | the inner one is declared first, so the outer field names a struct |
| `(node: Node, k: i32)` and `(Node, i32)` | yes, into one struct | a label is no part of a tuple's type |
| `(i32, f64)` | no | nothing to release |
| `(T, i32)` in a template | no | what is compiled is the instance, where `T` is known |

One struct stands for one list of element types. The result of a call and the name
that receives it therefore keep one type.

The struct's name is the tuple as it is written, `(Node, i32)`, so a diagnostic raised
later still shows what the author wrote.

## What it changes for a struct that holds a tuple

A struct owns what the tuples in it own. Copying such a struct in silence would make two
owners, so `let g = h;` asks for `own h` or `copy h` (E0794), as it does when the struct
holds the object directly.

## Limits

| Item | State | Where it would plug in |
|---|---|---|
| A part held through a trait, `(made(), 1)` where `made() : Named` | Never released, as before. Filed as a declined `name release` by this pass. A class field of that type is refused (E0709), but a tuple writes no field, so `trait_field_gate` skips the structs of `tuple_structs` | a release for a field held through a trait |
| A part returned out of a local tuple, `return t.0` | Leaks what a named struct leaks there | the walk that hands a part over, for structs |
| The editor | Keeps the tuple: the row runs only when code is emitted | none needed |

## Tests

| What | Where |
|---|---|
| Shapes, nesting, one release each | `crates/2-sema/axle_sema/tests/pipeline/owning_tuples.rs` |
| Every way a tuple is built, handed over and left | `tests/samples/compile_pass/tuples/owning_tuple_releases_its_parts_once.axle` |
| A thread's result nobody takes | `tests/samples/compile_pass/concurrency/a_thread_releases_the_tuple_its_entry_returns.axle` |

## See also

- [`own-arg-temps.md`](own-arg-temps.md) — naming an owned temporary so it can be released
- [`../../memory/ownership/aggregates.md`](../../memory/ownership/aggregates.md) — who owns a struct, an array, a tuple
- [`../../memory/runtime/synthesised-destructors.md`](../../memory/runtime/synthesised-destructors.md) — what one struct releases
- [`drop-insertion.md`](drop-insertion.md) — where the release is written
