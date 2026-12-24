# Match lowering

How `match value { arm, … }` becomes a `HirExprKind::Match`, and how each
AST `Pattern` becomes a `HirPattern`. A `match` is a chain of arms tested in
source order: the first arm whose pattern matches and whose guard holds runs.
Sema has to prove three things about that chain before codegen sees it: that
the arms agree on one result type, that every value is covered, and that no
arm is dead. Four files under `hir_builder/expr/ctrl/match_expr/`:

- `mod.rs` — `check`, the orchestrator: lowers the scrutinee, lowers each
  arm inside its own scope, settles the result type, runs the arm-type,
  exhaustiveness, and reachability checks, and builds the `HirMatch`.
- `pattern_lower.rs` — `convert_pattern` and the sub-converters for every
  shape but the variant one.
- `pattern_variant.rs` — `convert_variant_pattern` and its payload binding,
  plus the bare-name-is-a-variant test `convert_pattern` routes through.
- `exhaustive.rs` — `is_match_exhaustive`, `missing_enum_variants`,
  `pattern_is_irrefutable` and `pattern_is_catch_all`: the coverage and
  reachability predicates `mod.rs` asks.

The stamped facts each pattern carries (a variant's `discriminant` /
`variant_index`, a payload field index) are decided here and read as-is by
codegen — sema decides, codegen transcribes (CONV-001).

## The `HirPattern` surface

`axle_hir/src/pattern.rs` defines the lowered pattern codegen matches on
directly (no dependency on `axle_ast::pattern::Pattern`):

| Variant | Source form | Lowered to (codegen) |
|---|---|---|
| `Wildcard` | `_` | matches anything, binds nothing |
| `Binding(LocalId)` | `name` | matches anything, binds the scrutinee to the local |
| `IntLiteral` / `BoolLiteral` / `CharLiteral` | `42` / `true` / `'x'` | `icmp eq` against the scrutinee |
| `StringLiteral { value, scrutinee_nullable }` | `"start"` | `__stringEquals`, guarded by a present check when `scrutinee_nullable` |
| `NullLiteral` | `null` | `is_null scrutinee` |
| `IntRange { lo, hi, inclusive }` | `lo..hi` / `lo..=hi` / `'a'..='z'` | `(scrut >= lo) && (scrut <[=] hi)` |
| `ConstEq { value, scrutinee_nullable }` | a pattern name that named a file-scope constant | `icmp eq`, or `__stringEquals` when the constant is a `string` — guarded by a present check when `scrutinee_nullable` |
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
  **float literal** pattern, and a **binding nested inside an
  or-pattern** (`Some(x) | None`). These are the only patterns a valid
  program can lower to `Unsupported`.
- **Error recovery** — after a typed diagnostic already fired (a `null`
  pattern on a non-`Nullable` scrutinee, a string literal against a
  non-`string` scrutinee, an unknown / wrong-arity variant, a struct
  pattern whose type is unknown or mismatches the scrutinee, a range
  bound that is not an ordered scalar or whose two bounds disagree in
  kind), the pattern lands as `Unsupported` so the arm still type-checks
  structurally without a second cascade.

Either way the `Unsupported` tag is defence-in-depth: codegen emits an
explicit unsupported error rather than silently evaluating the arm to
`false`.

## Per-pattern lowering

`convert_pattern(ctx, pattern, scrutinee_ty, span)` dispatches on the AST
`Pattern`. A `Binding(name)` allocates a fresh `LocalId` at the scrutinee
type, registers it in the current scope, and pushes it onto
`current_locals` (so the arm body resolves references to it) — but only
after two disambiguations run first, in this order (`pattern_lower.rs`):

```
   AstPattern::Binding(name)
        │
        ▼
   const_value_ref(ctx, name)? ──found, arm-comparable type──▶ ConstEq { value }
        │ None
        ▼
   bare_name_is_enum_variant(ctx, name, scrutinee_ty)? ──yes──▶ convert_variant_pattern
        │ None                                                  (nullary EnumVariant)
        ▼
   HirPattern::Binding(LocalId)   (fresh local, registered in scope, pushed onto current_locals)
```

Reversing the order would be a soundness hole, not a style choice: skipping
the const check turns `match cmd { START => … }` into an irrefutable
binding that swallows every input silently, and skipping the variant check
turns a bare `Red` into a catch-all that mis-flags every later arm
unreachable.

- **Name naming a file-scope constant** (`const_value_ref`) — a global of
  a type an arm can compare (integer / `bool` / `char` / `string`) is a
  constant-equality pattern, lowered to `ConstEq`, not a fresh binding. A
  name the arm's own scope binds — a local or a parameter, whatever its
  mutability — or a constant of a type with no arm-emittable equality
  (`float`, a class) stays a binding. The rule is deliberately not
  scope-derived for locals: `let` is immutable by default, so keying on
  mutability would turn `match x { n => … }` into a comparison against
  whatever `n` holds, silently, for every immutable `n` in scope.
  `string`
  belongs in that set for the same reason the others do: as a binding it
  would be irrefutable, so `match cmd { START => … }` took that arm for
  every input and reported nothing.
- **Bare enum-variant name** (`bare_name_is_enum_variant`) — a bare `Red`
  (or qualified `Color::Red`) that names a nullary variant of the
  scrutinee's enum routes to the variant path, **not** a binding. This is
  load-bearing: left as a binding it would become an irrefutable catch-all
  that binds every value, so every later arm would be mis-flagged
  unreachable and the match wrongly judged exhaustive.

Otherwise, by pattern kind:

#### Literal

- `int` / `bool` / `char` map to the matching literal pattern.
- `null` maps to `NullLiteral` only against a `Nullable<T>` (or
  already-`Error`) scrutinee. On a non-nullable scrutinee it is dead code,
  rejected with E0001 (`null_pattern_on_non_nullable`).
- A `float` literal is not a pattern: the parser refuses it (`expected a pattern`), so no float pattern reaches the HIR.

#### String

- The literal is interned to a `StringId` and paired with
  `scrutinee_nullable`, read off the scrutinee's type by
  `string_scrutinee_nullability`: `string` answers `false`,
  `string | null` answers `true`, anything else fires E0001
  (`string_pattern_on_non_string`).
- The flag is stamped rather than re-derived because codegen's
  `pattern_matches` receives the scrutinee as an untyped value, and for a
  sub-pattern nested in a struct field it could not recover the field's type
  at all.
- `__stringEquals` dereferences both operands, so a `string | null` reaching
  it unguarded is a crash, not a wrong answer (CONV-001).
- A `const string` named in pattern position carries the same stamp for the
  same reason: it compares by content through the same call, and the operand
  that call dereferences is the scrutinee, about which the const's own type
  says nothing.

#### Variant

`convert_variant_pattern`, in `pattern_variant.rs`.

- **Resolution.** It resolves against the **scrutinee's** enum, which is the
  source of truth for the tag. A qualified `Enum::` prefix only names the
  enum, and only the final segment selects the variant. The stamped
  `discriminant` is the enum's own tag value, so it always matches what
  codegen compares.
- **Binding list.** It must match the variant's field count (nullary binds
  nothing; `Some(x)` binds one). A mismatch or an unknown variant fires a
  typed diagnostic and yields `Unsupported`.
- **Payload binders.** `bind_payload_locals` declares them as locals at their
  field types: it `zip`s each binder name to the variant's field type and
  returns `(field_index, local)` pairs, the index codegen GEPs to load the
  payload.

#### Or

`convert_or_pattern`: each branch is lowered independently against the same
scrutinee type. A branch that introduces **any** binding is rejected (see
below).

#### Struct

`convert_struct_pattern`.

- **Resolution.** It resolves the named type through the `IdTable` and
  requires the scrutinee to peel to the same class id (a static mismatch can
  never match: hard error, no runtime RTTI check). It lowers each listed
  field's sub-pattern at that field's type. Unlisted fields are implicit
  wildcards.
- **Field reads need an address (E0776).** A listed field is read through the
  scrutinee's **address**, so a non-empty pattern needs a pointer-represented
  scrutinee: `HirProgram::is_pointer_represented`, which is false for a
  value-type `struct` and for the tagged `{ i1, T }` pair a nullable of one
  lowers to. A non-empty pattern on a value scrutinee is E0776.
- **Empty pattern.** An empty field list reads nothing and needs no address,
  so `Vec2 {}` stays legal on a value.

#### Range

`convert_range_pattern`.

- Both bounds are arbitrary HIR expressions (literals, named constants,
  locals), so codegen evaluates them at the match site.
- Codegen emits two `icmp`s over the *scrutinee's* integer type, ordered by that
  type's signedness (an unsigned scrutinee uses the unsigned predicates), and
  extends each bound by its own type's signedness. All three of scrutinee,
  `lo` and `hi` must lower to an integer or a `char`. Each is
  checked and each raises a typed diagnostic (`range_pattern_on_non_integer`,
  `range_pattern_bound_not_integer`, both E0001) before yielding
  `Unsupported`.
- Float is excluded deliberately: it is numeric and ordered, so it reads as a
  legitimate bound and lowers to an `IntRange` codegen cannot materialise, an
  internal error at build time on a program sema accepted.
- The two bounds must also agree in kind: `char` and the integer types both
  lower to `i32`, so `'a'..9` would emit a comparison that runs and means
  nothing. This is the only place that can see it (E0001,
  `range_pattern_bound_mismatch`).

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

```
scrutinee ──► lower once
   │
   ▼  for each arm, inside its own scope
pattern (convert_pattern) ─► guard (must be Bool) ─► body
   │
   ▼
result type settled (first non-Error arm; any unit arm makes the match Unit)
   │
   ▼
arm types checked assignable (match_arm_mismatch)
   │
   ▼
exhaustiveness (is_match_exhaustive / missing_enum_variants)
   │
   ▼
reachability (unreachable_match_arm, duplicate_match_arm) ─► HirMatch
```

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
the first arm's type (all-`Error`) and then to `Unit` (no arms).

A **diverging** arm contributes no type — the usual `never` rule. `1 => { return
11; }` hands nothing back, and its body reads `Unit` only because a block that
exits has no value to be typed by; measuring the match against it types
`match m { 1 => { return 11; } _ => 22 }` as `Unit` while it plainly yields an
`i32` on the second arm. What that costs is not a wrong diagnostic: the
tail-expression router then declines to route the value, and the function runs
off its own end.

An arm that jumps to the loop around the match, `4 => { break; }`, contributes none
either: the question asked of an arm is `HirExpr::leaves_join`, which counts the jumps
beside the exits. The function goes on after such an arm, so `diverges` alone would
type the whole match `Unit`.

Every
later arm is then checked assignable to that type
(`AssignContext::MatchArm`); an incompatible arm fires `match_arm_mismatch`
without changing the settled type. There is no least-upper-bound across arm
types, so arms of related class types do not unify to their common ancestor
(see [Limits / Uncabled](#limits--uncabled)).

**One arm that yields nothing makes the whole match yield nothing**, and it
overrides the rule above. A block's value is its trailing expression, so the
arm of a statement-position match — `Quit => { running = false; }` — has the
type of the assignment it ends on, while the `_ => {}` beside it has `Unit`.
Typed off the first arm the match claims `bool` and the empty arm then reaches
the same slot with the unit value: an `i1` slot receiving an `i8`. With a
`bool` target that is a refusal at the store; with an `i32` one it is a silent
store of the wrong width, which is the same defect without the report.

`Unit` is what the arms actually agree on, so a match with a value-less
yielding arm is `Unit` and the arm-compatibility check is skipped whole —
there is no slot left for the arms to disagree about, and what an arm computes
on its way out is discarded. A *use* of such a match is then a typed error at
the use, which is where it can be explained. Codegen mirrors it: an arm of a
`Unit` match stores the unit value rather than coercing its own
(`expr/match_expr.rs`), since asking a `bool` to become the unit's `i8` is not
a conversion.

### Exhaustiveness

`check_exhaustiveness` skips an already-`Error` scrutinee, then asks
`is_match_exhaustive`, which proves coverage in exactly two cases:

1. Some arm is **irrefutable and unguarded** — a `Wildcard` / bare
   `Binding`, an `Or` with at least one irrefutable branch
   (`pattern_is_irrefutable` descends into `Or`, so `1 | _` counts), or a
   `Struct` pattern whose every listed field is a wildcard / binding
   (`Point { x: a, y: _ }` matches every `Point`). The struct arm is judged
   against the scrutinee type: lowering already refused a pattern naming a
   class the scrutinee is not, so the only value it can miss is `null`, and
   a `Nullable` scrutinee keeps it refutable. A nested struct or or-pattern
   in a field is not descended into (the walk holds no field types), so it
   leaves the arm refutable — the safe direction.
2. The scrutinee is `bool` and both `true` and `false` appear unguarded
   across the arms (`collect_bool_literals` flattens or-branches and also
   honours a `ConstEq` naming a file-scope `const bool` through the value
   the pre-pass evaluated into `HirGlobal::init`; a local never reaches a
   pattern as a comparison).

For an **enum** scrutinee, `missing_enum_variants` names the uncovered
variants (a guarded arm never contributes coverage). Coverage is by variant
index only: `HirPattern::EnumVariant::bindings` holds `LocalId`s, never a
nested pattern, so a variant arm cannot be refutable past its tag — the
proof is sound by that type, and the field's doc names this walk as its
dependent. A `Nullable<Enum>`
carries `null` as an extra inhabitant no variant covers, so an
all-variants-but-no-`null` match is reported non-exhaustive with `null`
listed. Integer / class exhaustiveness is deliberately not proven (it would
need range-coverage / closed-set analysis) — such a match needs an explicit
irrefutable arm. The diagnostics are `match_not_exhaustive_enum` (named
gaps), `match_not_exhaustive_nullable` (an uncovered `null`), and the
generic `match_not_exhaustive`.

### Reachability

`check_arm_reachability` walks the arms in source order and flags an arm
the chain can never reach, two ways.

**After an unguarded catch-all arm** (`unreachable_match_arm`) — codegen
builds the if/else chain in that order, so a wildcard or bare binding
consumes every remaining value (catches `match x { _ => 1, 2 => 3 }`).
"Catch-all" is the pattern's own shape (`pattern_is_catch_all`: `_`, a
binding, an `Or` carrying one), narrower on purpose than the
exhaustiveness proof: a struct pattern of bindings makes the match
exhaustive, but a `_` written after it is the arm the language required
before that totality was proven, so it stays accepted rather than being
reported dead.

**After the same literal** (`duplicate_match_arm`) — `literal_keys`
enumerates the values an arm claims, as a `LiteralKey` per int / bool /
char / interned string (`Or` flattens; a string is keyed by `StringId`,
which `intern_string` already dedupes). An arm is flagged only when it is
*entirely* literal and **every** key it names is already claimed, so
`0 => …, 0 | 1 => …` stays reachable. A guarded arm neither claims nor is
flagged: its guard may fail.

`literal_keys` answers `None` for a range, struct, const or variant
pattern, and `None` runs toward **silence** — those shapes claim nothing
and are never flagged, so a duplicate among them goes unreported. That is
the direction to fail in; the other one rejects programs that are correct.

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

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| Least-upper-bound of arm types (related class arms unify to a common ancestor) | not implemented; a mismatch is `match_arm_mismatch` | the result-type settlement in `match_expr/mod.rs` `check` |
| Exhaustiveness for integer and class scrutinees | not proven; such a match needs an explicit irrefutable arm | range-coverage or closed-set analysis in `exhaustive.rs` |
| Float literal pattern | refused by the parser (`expected a pattern, found 1.5`): a `match` on a float needs a guard or an `if` chain | a float arm in the pattern parser (`patterns.rs`), then a float comparison in `pattern_lower.rs` and codegen's `match_pattern.rs` |