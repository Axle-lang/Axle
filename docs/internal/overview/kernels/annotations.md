# The annotation engine — `axle_sema_kernel::annotation`

**What it is.** The generic reader that decides whether an `@name(...)` on a declaration is valid there and what values it states. **Why it matters.** One resolution walk feeds both the checker that reports refusals and the readers that use the values, so no reader can honour an annotation the checker refused.

**This page covers** the engine (`crates/2-sema/axle_sema_kernel/src/annotation/`), its
contract, and Axle's half of it (`hir_builder::annotation`): the table of
annotations, the site type and the wording of every diagnostic. The engine
knows shapes, never an annotation.

## The model

One annotation travels one way: lowered into the engine's form, resolved once
against the registry for its site, and split into what the site states and what
was refused.

```
@name(args) on a declaration
      │  lowered by Axle's side (hir_builder::annotation::resolve)
      ▼
Written<'a, P>[] ──resolve(&Registry<S>, written, site)──┐
                                                         ▼
                                  Resolution { resolved, refusals }
                                     │                        │
                          Resolved (readers)          Refusal[] (checker)
                          word · field · has          E0011 · E0012 · E0001
```

| Type | Role |
|---|---|
| `Spec<S>` | one annotation: `name`, the `sites: &[S]` it concerns, its `ValueShape`, a one-line `doc` |
| `ValueShape` | the shape of the value; variants below |
| `Registry<S>` | the specs by name; `suggest` answers an unknown name |
| `Written<'a, P>` | an annotation as written: name, `WrittenArg`s, position `P` |
| `resolve(&registry, &written, site)` | one walk → `Resolution { resolved, refusals }`, `#[must_use]` |
| `Resolved<'a>` | what the site states, once each: `word`, `field`, `has`, `value` |
| `Refusal<'a, P, S>` | one variant per way to fail a spec, carrying what a diagnostic needs |

A `WrittenArg` is an optional field name and a `Literal` (`Word`, `Text` or `Other`). `Registry::register` adds one more spec under the table's own rule, a taken name being refused: the door for an annotation defined outside the table.

### What each `ValueShape` takes

| Variant | Meaning |
|---|---|
| `Marker` | no argument; a repeat states nothing new and is not refused |
| `OneOf(words)` | an axis: one bare word; a second, different word contradicts it |
| `Fields(fields)` | named, optional, non-empty strings, each once across every annotation of the name on the site |
| `Free(Repeat)` | its own reader decodes the arguments; the engine judges name, site and repetition |

`Repeat::Once` refuses a second free annotation on the site, `Repeat::Accumulates` takes it.

## In the code

| Question | File | Entry point |
|---|---|---|
| Resolve one site | `crates/2-sema/axle_sema_kernel/src/annotation/resolve.rs` | `resolve` |
| Suggest for an unknown name | `crates/2-sema/axle_sema_kernel/src/annotation/registry.rs` | `Registry::suggest` |
| Which names Axle has | `crates/2-sema/axle_sema_lowering/src/hir_builder/annotation/vocabulary.rs` | `SPECS`, `STDLIB_SPECS` |
| Report refusals | `crates/2-sema/axle_sema_lowering/src/hir_builder/pre_passes/annotation_check.rs` | `annotation::check` |
| Read values | `crates/2-sema/axle_sema_lowering/src/hir_builder/function/declared.rs` | `annotation::read` |

Guard: `crates/2-sema/axle_sema_kernel/src/annotation/resolve/tests.rs`.

## Which annotations Axle registers

| Name | Shape | Sites |
|---|---|---|
| `@target` | `Free(Once)` | functions, methods, type declarations, globals, type aliases, `use`, `extern` blocks |
| `@link` | `Fields` | functions, native or not |
| `@float`, `@heat`, `@inline` | `OneOf` | functions and methods, native methods included |
| `@layout` | `OneOf` | classes, structs |
| `@upsert` | `Free(Once)` | methods, native or not |
| `@derive` | `Free(Accumulates)` | classes, structs, enums |
| `@wait` | `OneOf` | natives only, **stdlib sources only** |

`@vectorize` and `@unroll` are not in this table: the parser reads them into the loop statement's AST node.

## The contract

**One walk, both halves.** The values a site states and the annotations it
refused come out of the same resolution. A checker reports the refusals; a
reader takes the values. A reader therefore never decodes an annotation on its
own, and never honours one the checker refused — a refused annotation states
nothing in `Resolved`.

**Suggestions for an unknown name, in order:**

1. a value of an axis written as a name (`fast` → `float(fast)`);
2. a known name extended with `_…` (`link_name` → `link`);
3. the closest known name by `edit_distance`.

**First value stands.** A second, different word on an axis is `ConflictingWords` (the same word twice is accepted). A field written again, in the same or another annotation of the name, is `RepeatedField`. A second free annotation written `Repeat::Once` is `Repeated`.

Either way the first value is the one `Resolved` holds. A shape-only reader such as `axle_ast::declaration::link_symbol` agrees with it on every program the refusals let through.

A free annotation's reader cannot tell two values apart, so a repeat is refused unless the annotation declares its values add up (`@derive(Eq)` then `@derive(Hash)`, `Repeat::Accumulates`). A second `@target` would otherwise be a predicate no reader sees.

An annotation holding a repeated or empty field is refused whole: a valid
sibling field written beside it states nothing either.

### Refusals and their codes

Axle maps each `Refusal` variant to one diagnostic family. The engine never
chooses a code; `hir_builder::annotation::report` does.

| Refusal | Diagnostic |
|---|---|
| `Unknown`, `MissingWord`, `UnknownWord`, `UnknownField` | E0011 |
| `Misplaced` | E0012 |
| `ConflictingWords`, `Repeated`, `RepeatedField`, `UnexpectedArguments`, `NoFields`, `PositionalField`, `BadFieldValue` | E0001 |

## Axle's side

Axle's half lives in `hir_builder::annotation`, one file per question:

| File | Answers |
|---|---|
| `vocabulary.rs` | which names exist — the table, the only list of names — and `Vocabulary`, the handle a source is held to |
| `site.rs` | which `Site` a declaration is |
| `members.rs` | which methods (each with the type it is declared on) and fields a declaration carries — the one enumeration `pre_passes::annotation_check`, `pre_passes::target_filter` and `pre_passes::declared_bindings` share |
| `resolve.rs` | the two doors: `check` (the pass `pre_passes::annotation_check`) and `read` (every lowering that takes a value), each taking the vocabulary it holds the annotations to |
| `binding.rs` | the two facts a module's siblings need before it is lowered — `@wait` and `@link` — read as one `DeclaredBinding` |
| `report.rs` | the wording of each refusal: unknown name, missing or unknown axis word, unknown field → E0011; off its sites → E0012; malformed or contradictory → E0001 |

### Two vocabularies

`Vocabulary::program()` and `Vocabulary::stdlib()`, each built once. The stdlib
one clones the program's registry and `register`s on the clone what only the
stdlib may write (`@wait`, a claim about the Rust behind a native). So "a
stdlib module is refused everything a program is" holds by construction, and to
a program the stdlib's names do not exist: E0011, and absent from every list
it is shown.

A compilation picks its vocabulary in one place, `LoweringOptions::annotations`,
derived from `is_stdlib_module` rather than stored beside it. Everything reads
it there: the check (`LoweringOptions::vet_and_select`), every lowering, the
stdlib prediscovery and the editor's completion
(`AnalyzeOptions::declaration_annotations`).

### Sites that need a word

- **Natives.** A function or method that imports its symbol (`extern "C" fn
  …;`) is a `ForeignFunction` / `ForeignMethod`. A native has no body to read,
  so the stdlib's `@wait` sits there and nowhere else (a body's waits are read
  off the calls it makes); a native method takes every annotation a method
  takes.
- **`extern … from` blocks.** The block is a site of its own, `ExternBlock`, and
  takes `@target` alone: a selection said of every member is what a block means,
  while a binding (`@link`, `@wait`) names one declaration and would silently
  name them all.

  A member carries the block's annotations ahead of its own
  (`ExternBlockOrigin::block_annotation_count` says how many), and
  `pre_passes::annotation_check` holds each layer to its site — the block's to
  `ExternBlock`, reported once per block, the member's to its own.

  A member's `@target` beside the block's is therefore a narrowing
  (`target_filter` requires both), not one annotation written twice.

### The binding the stdlib build relies on

`function::declared` stamps the `DeclaredBinding` on the `HirFunction`;
`pre_passes::declared_bindings` (`axle_sema::declared_bindings`) hands the same
reading to the stdlib build's prediscovery, after the same `@target` selection
and keyed by the name each function lowers under. The build then holds every
function's lowered `HirFunction::wait` to the prediscovered word and fails on a
divergence (`build_modules::wait_export`).

## Limits / Uncabled

What the engine resolves is read at lowering and not carried further. The extensions the contract admits without changing are these.

| Item | State | Where it would plug in |
|---|---|---|
| A `Resolved` carried on the HIR node instead of re-read at each lowering | Not built. Lowerings re-run `resolve` over the written annotation. | HIR annotation field in `axle_hir`, filled by the lowering that reads it. |
| A `Free` annotation with a checked argument shape | Not built. Its own reader decodes the arguments and the engine judges only name, site and repetition. | A typed `ValueShape` beside `Free`. |
| `Registry::register` opened to annotations declared by a program | Not built. Only the compiler's table and the stdlib-only annotations are registered. | `Vocabulary::program()` in `hir_builder::annotation::vocabulary`. |

## See also

- [`../../language/resources-and-annotations.md`](../../language/resources-and-annotations.md) —
  the surface: which annotations Axle spells, and what each one asks for.
- [`../../sema/pipeline/overview.md`](../../sema/pipeline/overview.md) — the check runs before
  lowering, ahead of the `@target` filter.
