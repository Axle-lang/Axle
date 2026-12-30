# Pre-passes — preregister + lower_declarations

**What this page covers.** The walkers that run over the AST before any body is
lowered.

They exist to remove declaration-order constraints. A function may call one
defined below it, a class may call a method of a class declared further down,
and a trait impl may precede its trait.

Each pass fills in one kind of fact, so a later pass can rely on everything an
earlier one settled.

```text
AST ─► preregister_ids ─► preregister_signatures ─► preregister_field_layouts
    ─► preregister_method_tables ─► check_inheritance ─► preregister_inheritance
    ─► define_enums ─► lower_declarations ─► HIR bodies
```

## The 8 passes

| Pass | Role |
|---|---|
| [`preregister_ids`](#preregister_ids) | Allocate a `TypeId` per declaration and a `FunctionId` per fn. Bodies untouched. |
| [`preregister_signatures`](#preregister_signatures) | Resolve parameter and return types so call sites see signatures before bodies are walked. |
| [`preregister_field_layouts`](#preregister_field_layouts) | Compute the flattened, base-first field layout of every class body. |
| [`preregister_method_tables`](#preregister_method_tables) | Install the method table of every type that declares methods. |
| [`check_inheritance`](#check_inheritance) | Validate the inheritance graph once every type id is registered, independent of declaration order (E0032). |
| [`preregister_inheritance`](#preregister_inheritance) | Resolve every class's and exception's `extends Base : Trait` clause onto its reserved slot, once. |
| [`define_enums`](#define_enums) | Write every enum's definition: variants, payload types, tags, methods. |
| `lower_declarations` | Walks bodies. Builds `HirFunction` / `HirTypeDef` payloads in the reserved slots. |

**A refused declaration is skipped by every later pass.** When pass 1 refuses a
declaration because the library already holds its name (`E0003`), the name still
resolves — to the library's class.

Each pass that walks the declarations asks `IdTable::declared_type` instead of
`lookup_type`. `declared_type` answers `None` for a refused name:

| Pass that walks the declarations |
|---|
| `preregister_signatures` |
| `preregister_field_layouts` |
| `preregister_method_tables` |
| `check_inheritance` |
| `preregister_inheritance` |
| `define_enums` |
| the fid join `class_method_fids` |

A pass that resolved the bare name would install the refused class's constructor
and method table on the library class. The library's own methods would then read
as missing, in a cascade after the one error that mattered.

### `preregister_ids`

- Allocates a `TypeId` for each struct/class/**exception**/trait/enum/alias.
- Allocates a `FunctionId` for each fn, including mangled class, **struct, and
  enum** body methods.
- Each reserved method slot is recorded per declaration position in
  `class_method_decl_fids`.
- Bodies are untouched.

### `preregister_signatures`

- Resolves parameter and return types so call-site type checks have
  signatures available before bodies are walked.
- A `static fn` records **no** implicit `self` (mirrors `convert_method`).
  The `self` it records for instance methods is the canonical
  `HeapOwned<User(class)>` pointer form `HirParameter::self_param` emits.
- It also records the **`HirFunctionKind`** — see below.
- It covers a **`struct`**'s and an **`enum`**'s methods as well as a class's.
  Without that hook such a method would keep pass 1's placeholder, an empty parameter list, so
  a sibling lowered earlier would resolve it as `E0006 wrong argument count`
  and the body would compile only once its callee happened to be declared
  above it.

### `preregister_field_layouts`

- Computes the flattened, base-first field layout of every user declaration
  with a class body: a `class` or an `exception`, reached through
  `Declaration::class_body`.
- `class B : A` stores `[A's fields…, B's own…]`.
- `field.index` is the real layout offset every later pass and codegen GEP
  reads.

### `preregister_method_tables`

- Installs the method table of every class, exception and `struct`: name →
  overloads, with the `MethodId` / `FunctionId` / rung of each.
- Each goes through the builder its own lowering uses
  (`type_def::class_methods`, `build_struct_method_table`). Diagnostics are
  silenced here, since pass 3 covers the same members on the same spans.
- An `enum` gets its table with its definition, in [`define_enums`](#define_enums).
- Without it, a type's table would exist only while that type was lowered, so
  a call written **above** the declaration it names would find no table and be
  refused with `E0015` (`C` has no method `m`): the type
  resolved, the method denied beside it. It would strike a static body, an
  instance body and a free function alike, on a static callee or an instance
  one.

### `check_inheritance`

- It rejects any inheritance cycle (E0032).
- A chain that exhausts the depth bound is refused as too deep, not called a cycle.
- The guard lives here and not in per-class body lowering, because a
  forward-referenced base is still a placeholder during `lower_declarations`.

Whether a `base` edge crosses between the class and exception circuits is a
different question. `hir_checks::type_circuit` answers it later (E0001), where a
synthesised base carries the variant that decides it.

### `preregister_inheritance`

- Resolves the `extends Base : Trait` clause of every user `class` and `exception`
  and writes `base` and `traits` onto the reserved slot
  (`HirProgram::set_reserved_inheritance`). It also records each trait edge's
  type arguments, which the trait-application half of assignability reads.
- The subtype relation reads those two fields straight off the type table
  (`class_declares_trait`, the base chain), while bodies are lowered. Without this
  pass a class is a reservation with no base and no traits until pass 3
  reaches it, so a body written above it refuses `Shared<Sum>` for
  `Shared<Kern>`, a `Sum` for a `Kern`, or a `Der` for a `Base`, with `E0001`.
- The clause is resolved **once**: the result waits in
  `SignatureTable::inheritance`, and the declaration's own lowering takes it
  (`class_inherit::inheritance_of`). A second resolution would report the
  clause's diagnostics twice and record its trait edges twice.

### `define_enums`

An enum is read by its *contents*: a body builds a variant, matches one, or names one
that does not exist. All of that is on the declaration, with nothing to inherit and no
body to infer from, so the definition is complete before any body lowers.

| A body written above `enum Slot { Full(Obj), Empty }` | Answer |
|---|---|
| `Slot::Full(o)` | builds the variant |
| `match (s) { Slot::Full(o) => …, Slot::Empty => … }` | binds the payload |
| `Slot::Wrong` | `E0001`, no such variant |

It runs last because a payload may be a generic application, whose bounds are checked
against the supertypes `preregister_inheritance` records.
`lower_declarations` lowers the enum's methods and never writes the definition again.

Guards: `tests/samples/compile_pass/enums/an_enum_is_used_above_its_declaration.axle`,
`tests/samples/compile_fail/enums/a_missing_variant_of_an_enum_declared_below_is_refused.axle`.

## A `class` and an `exception` are two declarations, one body grammar

`exception E extends Base { … }` is [`axle_ast::declaration::ExceptionDecl`](/crates/0-base/axle_ast/src/declaration/exception.rs),
its own `DeclarationKind`, not a `ClassDecl` carrying a flag. It declares a
name, a base, the traits it may not have, its members and its annotations —
and nothing else: no type parameters it would only be refused for, no `when`
groups, no `extern` layout.

What the two share is the **body**: fields, methods, a constructor, a
destructor. `Declaration::class_body` borrows that part out of either as a
`ClassBody { name, base, traits, members }`.

Every pass whose subject *is* the body takes the view rather than one of the two
nodes:

- `preregister_ids` (through `reserve_member`), the field layouts and the method tables;
- the inheritance graph, the port surface and the stdlib pre-discovery;
- the `pub static` fields `record_exports` publishes to a dependent crate.

Matching one variant there is how a pass stops seeing the other without a word: a
reader that matches `Class` alone never publishes an exception's `pub static`
constants to a dependent crate.

What is not shared has its own door: `class_def` and `exception_def`, both in
`type_def/class.rs`, call `lower_shared_body`, then each states what
only it can — a class's type parameters and their bounds, an exception's
refusal of the clause it may not write (E0001) and its distinct
`HirTypeDef::Exception` circuit.

## What pass 1 reserves, and why the kind is part of it too

A reservation is a real slot pushed up front, so a type synthesised mid-lowering
cannot take an id that is already promised. Pass 3 fills the slots in **source
order**, so while declaration *k* is lowered every type declared after it is
still a reservation — and a lowering-time rule that asks about one of those gets
its answer from the reservation.

So the reservation carries the **declared kind**
([`HirTypeDef::reserved`](/crates/0-base/axle_hir/src/program/model/type_defs/type_def_accessors.rs)).
A kind-blind reservation — every declaration reserved as an empty `Struct` —
would answer two rules wrongly for anything declared below its use:

- `b as i32` on an `enum`: `HirProgram::is_enum_type` would answer "not an
  enum", the `EnumToInt` arm would be skipped, and the program would be refused
  with ``Cannot cast `Btn` to `i32` ``.
- `Box { x: 7 }` on a `class`: the refusal that keeps a class from being
  brace-initialised (E0741 — a class carries a runtime type tag brace-init
  cannot populate) asks whether the type is a class, so it would not fire. The
  object would come out **untagged** and `c is Box` would answer `false`: a
  silently wrong program, not a bad diagnostic.

What a reservation does **not** carry is contents, and that half is held by
`HirProgram::resolved_def`, which returns `None` for one.

Every predicate that folds over a definition's fields or variants answers the
permissive way on an empty collection (`.iter().all(…)` over nothing is `true`),
so a reservation must not reach the fold at all:

| Predicate on a reservation, read naively | Consequence |
|---|---|
| `is_tag_only_enum` | a payload-*bearing* enum is called a scalar with nothing to release: a leak |
| `is_inert_value_type` | anything is called inert, and its own doc calls a wrong `true` a double free |

Both ask through `resolved_def` and answer `false` on a reservation: not resolved
yet is not *known* inert.

A **kind** question needs no such care and stays on `HirProgram` — the
reservation carries the kind, so the answer is true.

## What pass 2 records, and why the kind is part of it

A call site asks the placeholder two questions, not one: *how many arguments does
this take* and *does it take a receiver*.

The second is `HirFunctionKind`. `finish_method_call`
(`expr/dispatch/calls/method/finish.rs`) reads `kind.is_static_method()` to
decide whether to synthesise a receiver.

Left at the `Free` default until pass 3, every `static fn` would read as an
instance method while it is undeclared: a call written above the declaration
gets a receiver in front of the user arguments, and the mismatch surfaces as
`E0006`, one argument too many, against the callee whose count is the one
correct number in sight.

So pass 2 stamps the kind from the same descriptor the arity comes from
(`SignatureDesc::kind`, via `member_kind`), mirroring what
`function::builder` will settle in pass 3: `Method` / `StaticMethod` /
`Constructor` / `Destructor`, with the receiver at `ParamId(0)` — the
position `record_with_self` pushes it into. The two cannot disagree
because a single descriptor produces both.

## What pass 1 does with a `use`

```
                       RegisterVisitor::on_use(path)
                                │
      root names a declared dependency? ──yes──▶ xcrate::register_xcrate_use
                                │ no                (resolves each leaf against
                                ▼                    that crate's export table:
              classify against the stdlib            E0036 / E0028)
                                │
    joined path == a stdlib module, or a
    strict prefix of one? ──yes──▶ module alias
                                │ no
                                ▼
                          SymbolImport { alias, name, written_module }
                                │
   names/aliases an INTERNAL_PREFIX (__) symbol,
   outside a stdlib module? ──yes──▶ E0002 reserved_internal_identifier
                                │ no
                                ▼
   StdlibMetadata::resolve_import(written_module, name)
        ├─ exported by that module, or any module below it ──▶ ok, proceeds
        ├─ symbol_home finds it under a different module ────▶ E0756 import_not_under_path
        ├─ resolves_as_member (a class member instead) ───────▶ passes through, diagnosed
        │                                                       better at the call site (E0002)
        ├─ non-`std` root, or an empty metadata blob ──────────▶ passes through untouched
        └─ nothing declares the symbol ─────────────────────────▶ E0756 import_names_nothing
                                │
                                ▼
   register_import_binding — competed against the fn/type/global/import
   namespaces (E0003 on a collision), alias recorded
```

`RegisterVisitor::on_use` routes by the path's **root** before anything else: a
root naming a declared dependency goes to `xcrate::register_xcrate_use`, which
resolves each leaf against that crate's export table (E0036 / E0028). Everything
else is classified against the standard library.

**Classification** (`pre_passes/use_tree.rs`, `classify_use_bindings`) splits a
tree's leaves in two:

| Leaf | Becomes |
|---|---|
| its joined path matches a stdlib module exactly, or is a strict prefix of one | a **module** alias |
| anything else | a **symbol** |

Short spellings resolve first through `stdlib_metadata::canonical_module_path`,
which derives the alias from the module list rather than tabulating it. A written
`std/<stem>` maps to the single module under `std/` whose last segment is
`<stem>` (so `std::math` reaches `std/numeric/math`), and stays unresolved when
the stem is ambiguous.

A `SymbolImport` carries three fields, and the third is the reason it is a type
rather than a pair: `alias`, `name`, and **`written_module`** — the module path
as the author wrote it. The leaf alone cannot say whether an import is
legitimate, because `malloc` exists and `use std::io::malloc;` still names a
group that does not hold it.

**The `__` gate** comes first: a leaf naming — or aliased to — an
`INTERNAL_PREFIX` symbol is refused with `reserved_internal_identifier`
(**E0002**) outside a stdlib module. That prefix is what keeps the helpers the
primitive-method tables resolve to (`__f64Sqrt`, `__stringTrim`) out of the user
namespace, so the gate is what makes that claim true rather than conventional.

**The path check** (`register_refusals::stdlib_path_holds`) asks
`StdlibMetadata::resolve_import`: the symbol must be exported by the module named
exactly, or by any module below it. A miss is
[E0756](../../errors/codes/types-and-members.md#stdlib-import-paths-e0756), in one
of two spellings:

- `import_not_under_path` when `symbol_home` finds the symbol elsewhere;
- `import_names_nothing` when nothing declares it.

Three cases pass through untouched:

- a non-`std` root (checked where it is understood);
- an empty metadata blob (no library to be absent from);
- a name `resolves_as_member` finds as a class member, which the call site diagnoses better (E0002).

A leaf that survives all of this reaches `register_import_binding`, which
competes it against the function / type / global / import namespaces (E0003 on a
collision) and records the alias.

## `freeze()` after `lower_declarations`

```rust
ctx.naming.ids.freeze()
```

Locks the name → id tables and publishes `next_node_id` on the program, so
later passes mint fresh `HirNodeId`s without colliding.

- Every typed setter on `IdTable` asserts `assert_unfrozen`, so a transform
  cannot mint an id codegen would not recognise.
- The `try_insert_*` pair reports a collision and writes nothing on it. The
  first declaration of a name is the one the table keeps, and E0003 points at
  the duplicate.

### What the freeze does not reach

The freeze reaches the **maps**, not the id-indexed **vectors**:
`HirProgram::{functions, types, globals}` are append-only, never frozen.

- `push_function` / `push_type` / `push_global` mint the id from the table
  length, so a push after the freeze moves no id already handed out. That is
  what lets `synth_destructors` and `machine_lowering` push below.
- The only forbidden write is a direct `.push` on the `pub` field, the one
  caller that could compute its own id.
  `check_program_tables_pushed_through_one_door.sh` holds every crate but
  `axle_hir` to that.

## Source

- `crates/2-sema/axle_sema_lowering/src/hir_builder/pre_passes/preregister_ids.rs`
- `crates/2-sema/axle_sema_lowering/src/hir_builder/pre_passes/preregister_reserve.rs`
- `crates/2-sema/axle_sema_lowering/src/hir_builder/pre_passes/preregister_signatures.rs`
- `crates/2-sema/axle_sema_lowering/src/hir_builder/pre_passes/field_layouts.rs`
- `crates/2-sema/axle_sema_lowering/src/hir_builder/pre_passes/method_tables.rs`
- `crates/2-sema/axle_sema_lowering/src/hir_builder/type_def/class_methods.rs`
- `crates/2-sema/axle_sema_lowering/src/hir_builder/pre_passes/inheritance_check.rs`
- `crates/2-sema/axle_sema_lowering/src/hir_builder/pre_passes/inheritance_clause.rs`
- `crates/2-sema/axle_sema_lowering/src/hir_builder/pre_passes/lower_decls.rs`
- `crates/2-sema/axle_sema_lowering/src/hir_builder/pre_passes/use_tree.rs`
- `crates/2-sema/axle_sema_lowering/src/hir_builder/pre_passes/xcrate.rs`

## See also

- [`overview.md`](overview.md) — full orchestration
- [`../lowering/lower-ctx.md`](../lowering/lower-ctx.md) — LowerCtx state during the walk
- [`../lowering/type-resolution.md`](../lowering/type-resolution.md) — IdTable lookup
- [`../../language/modules-and-imports.md`](../../language/modules-and-imports.md) — the `use` surface these passes implement
