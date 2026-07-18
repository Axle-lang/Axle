# Match lowering

How `match value { arm, … }` becomes a `HirExprKind::Match`, and how each
AST `Pattern` becomes a `HirPattern`. Two files under
`hir_builder/expr/ctrl/match_expr/`:

- `mod.rs` — `check`, the orchestrator: lowers the scrutinee, lowers each
  arm inside its own scope, settles the result type, runs the arm-type,
  exhaustiveness, and reachability checks, and builds the `HirMatch`.
- `pattern_lower.rs` — `convert_pattern` and its per-shape sub-converters.

The stamped facts each pattern carries (a variant's `discriminant` /
`variant_index`, a payload field index) are decided here and read as-is by
codegen — sema decides, codegen transcribes (CONV-001).

## The `HirPattern` surface

`axle_hir/src/pattern.rs` defines the lowered pattern codegen matches on
directly (no dependency on `axle_ast::Pattern`):

| Variant | Source form | Lowered to (codegen) |
|---|---|---|
| `Wildcard` | `_` | matches anything, binds nothing |
| `Binding(LocalId)` | `name` | matches anything, binds the scrutinee to the local |
| `IntLiteral` / `BoolLiteral` / `CharLiteral` | `42` / `true` / `'x'` | `icmp eq` against the scrutinee |
| `NullLiteral` | `null` | `is_null scrutinee` |
| `IntRange { lo, hi, inclusive }` | `lo..hi` / `lo..=hi` | `(scrut >= lo) && (scrut <[=] hi)` |
| `ConstEq { value }` | a pattern name that resolved to a `const` | `icmp eq` against the evaluated constant |
| `Or(Vec<HirPattern>)` | `a \| b \| c` | branches folded with `or` |
| `Struct { class_id, fields }` | `Point { x: 0 }` | GEP each listed field, recurse, `and` the results |
| `EnumVariant { enum_ty, variant_index, discriminant, bindings }` | `Color::Red` / `Some(x)` | compare the tag against `discriminant`, then bind payload fields |
| `Unsupported(String)` | see below | codegen surfaces `CodegenError::Unsupported` |

`HirPattern::matches_any()` is the root-only irrefutability primitive —
`true` for `Wildcard` and `Binding` only (the descent into `Or` lives in
the exhaustiveness logic, not here).

### The `Unsupported` set

`Unsupported` carries a description string and plays two roles:

- **Shapes codegen cannot lower**, reached on well-formed source — a
  **float or string literal** pattern, and a **binding nested inside an
  or-pattern** (`Some(x) | None`). These are the only patterns a valid
  program can lower to `Unsupported`.
- **Error recovery** — after a typed diagnostic already fired (a `null`
  pattern on a non-`Nullable` scrutinee, an unknown / wrong-arity variant,
  a struct pattern whose type is unknown or mismatches the scrutinee, a
  non-numeric range bound), the pattern lands as `Unsupported` so the arm
  still type-checks structurally without a second cascade.

Either way the `Unsupported` tag is defence-in-depth: codegen emits an
explicit unsupported error rather than silently evaluating the arm to
`false`.

## Per-pattern lowering

`convert_pattern(ctx, pattern, scrutinee_ty, span)` dispatches on the AST
`Pattern`. A `Binding(name)` allocates a fresh `LocalId` at the scrutinee
type, registers it in the current scope, and pushes it onto
`current_locals` (so the arm body resolves references to it) — but only
after two disambiguations run first:

- **Name resolving to a `const`** (`const_value_ref`) — an immutable
  local / param / global of an `icmp`-comparable type (integer / `bool` /
  `char`) is a constant-equality pattern, lowered to `ConstEq`, not a fresh
  binding. A mutable `let`/`var` or a non-comparable const stays a binding.
- **Bare enum-variant name** (`bare_name_is_enum_variant`) — a bare `Red`
  (or qualified `Color::Red`) that names a nullary variant of the
  scrutinee's enum routes to the variant path, **not** a binding. This is
  load-bearing: left as a binding it would become an irrefutable catch-all
  that binds every value, so every later arm would be mis-flagged
  unreachable and the match wrongly judged exhaustive.

Otherwise:

- **Literals** — `int` / `bool` / `char` map to the matching literal
  pattern; `null` maps to `NullLiteral` only against a `Nullable<T>` (or
  already-`Error`) scrutinee — on a non-nullable scrutinee it is dead code,
  rejected with E0001 (`null_pattern_on_non_nullable`). A `float` or
  `string` literal maps to `Unsupported`.
- **Variant** (`convert_variant_pattern`) — resolves against the
  **scrutinee's** enum, which is the source of truth for the tag: a
  qualified `Enum::` prefix only names the enum, and only the final segment
  selects the variant. The stamped `discriminant` is the enum's own tag
  value so it always matches what codegen compares. A binding list must
  match the variant's field count (nullary binds nothing; `Some(x)` binds
  one); a mismatch or an unknown variant fires a typed diagnostic and
  yields `Unsupported`. Payload binders are declared as locals at their
  field types by `bind_payload_locals`, which `zip`s each binder name to
  the variant's field type and returns `(field_index, local)` pairs — the
  index codegen GEPs to load the payload.
- **Or** (`convert_or_pattern`) — each branch is lowered independently
  against the same scrutinee type; a branch that introduces **any** binding
  is rejected (see below).
- **Struct** (`convert_struct_pattern`) — resolves the named type through
  the `IdTable`, requires the scrutinee to peel to the same class id (a
  static mismatch can never match — hard error, no runtime RTTI check), and
  lowers each listed field's sub-pattern at that field's type. Unlisted
  fields are implicit wildcards.
- **Range** (`convert_range_pattern`) — both bounds are arbitrary HIR
  expressions (literals, named constants, locals), so codegen evaluates
  them at the match site; a non-numeric bound (that is not already `Error`)
  yields `Unsupported`.

### `pattern_binds` and the or-pattern binding ban

A branch of an or-pattern may not introduce a binding. `pattern_binds` is
the recursive predicate that enforces it: it returns `true` for a root
`Binding`, an `EnumVariant` with a non-empty payload binding list, a
`Struct` whose sub-patterns bind, or an `Or` whose branches bind — so a
binding nested arbitrarily deep (`Some(x) | None`) is caught, not just a
top-level one. When `convert_or_pattern` sees a binding branch it raises
E0001 (`or_pattern_binding`) and yields `Unsupported`.

The reason is a memory-safety one. Codegen folds the branches with `or` and
evaluates the arm body once; the sibling branches never initialise the same
local, so a value matched on the *other* branch would leave that local's
slot uninitialised. Reading it in the arm body is an uninitialised read — a
garbage pointer for a heap payload, i.e. a segfault — so the binding branch
is rejected before it can reach codegen.

## Arm orchestration (`check`)

Each arm is lowered inside its own scope (`with_scope`) so a `Binding` from
one arm cannot leak into the next; the guard **and** body are lowered
inside that scope so a guard sees the arm's bindings (`Some(x) if x > 0`).
A guard must be `Bool` — a non-`Bool`, non-`Error` guard fires
`match_guard_not_bool` rather than handing codegen a non-`i1` condition.

### Result type

The match collapses to one value slot, so all arm bodies must share a type.
The match's type is **the first non-`Error` arm's body type** — an
already-diagnosed first arm (`HirType::Error`) must not poison the whole
match and cascade false mismatches onto every later arm. It falls back to
the first arm's type (all-`Error`) and then to `Unit` (no arms). Every
later arm is then checked assignable to that type
(`AssignContext::MatchArm`); an incompatible arm fires `match_arm_mismatch`
without changing the settled type. A full least-upper-bound across arm
types (so arms of related class types unify to their common ancestor) is a
deferred item tracked in `.claude/roadmap/remaining.md`.

### Exhaustiveness

`check_exhaustiveness` skips an already-`Error` scrutinee, then asks
`is_match_exhaustive`, which proves coverage in exactly two cases:

1. Some arm is **irrefutable and unguarded** — a `Wildcard` / bare
   `Binding`, or an `Or` with at least one irrefutable branch
   (`pattern_is_irrefutable` descends into `Or`, so `1 | _` counts).
2. The scrutinee is `bool` and both `true` and `false` appear unguarded
   across the arms (`collect_bool_literals` flattens or-branches and also
   honours a `ConstEq` naming a known-`bool` const).

For an **enum** scrutinee, `missing_enum_variants` names the uncovered
variants (a guarded arm never contributes coverage). A `Nullable<Enum>`
carries `null` as an extra inhabitant no variant covers, so an
all-variants-but-no-`null` match is reported non-exhaustive with `null`
listed. Integer / class exhaustiveness is deliberately not proven (it would
need range-coverage / closed-set analysis) — such a match needs an explicit
irrefutable arm. The diagnostics are `match_not_exhaustive_enum` (named
gaps), `match_not_exhaustive_nullable` (an uncovered `null`), and the
generic `match_not_exhaustive`.

### Reachability

`check_arm_reachability` walks the arms in source order and flags every arm
after the first unguarded irrefutable one as dead code
(`unreachable_match_arm`) — codegen builds the if/else chain in that order,
so a wildcard or bare binding consumes every remaining value (catches
`match x { _ => 1, 2 => 3 }`).

## What codegen reads

The `HirMatch { scrutinee, arms }` node reaches codegen with every routing
fact already stamped, so the codegen dispatchers only transcribe them
(CONV-001):

- `EnumVariant.discriminant` — the tag value codegen compares the
  scrutinee's tag against; `variant_index` — the variant's ordinal; each
  `(field_index, LocalId)` binding — the payload field to GEP/load into its
  local.
- `ConstEq.value` and the `IntRange` bounds — HIR expressions codegen
  evaluates at the match site.
- `Struct.fields` — `(layout_index, sub-pattern)` pairs codegen GEPs and
  recurses into.

See [`../../codegen/pipeline/dispatch.md`](../../codegen/pipeline/dispatch.md)
for the `Match` routing (`match_expr.rs` + `match_enum.rs`).

## See also

- `crates/0-base/axle_hir/README.md` — the HIR node inventory (`HirPattern`,
  `HirMatch`).
- [`type-resolution.md`](type-resolution.md) — how the scrutinee / bound
  local types resolve (`IdTable` + `ScopeEnv`).
- [`../typing/type-narrowing.md`](../typing/type-narrowing.md) — the `is`
  smart-cast, a distinct flow-narrowing mechanism (not pattern matching).
- [`../../codegen/pipeline/dispatch.md`](../../codegen/pipeline/dispatch.md)
  — the codegen `Match` lowerers that read the stamped facts.
