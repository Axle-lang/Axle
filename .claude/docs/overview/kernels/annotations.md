# The annotation engine — `axle_sema_kernel::annotation`

Whether an `@<name>(…)` written on a declaration means something there, and what.
The engine knows shapes, never an annotation: Axle's table of annotations, its
site type and the wording of every diagnostic live in sema
(`hir_builder::annotation`).

## The model

| Type | Role |
|---|---|
| `Spec<S>` | one annotation: `name`, the `sites: &[S]` it concerns, the `ValueShape` of its value, a one-line `doc` |
| `ValueShape` | `Marker` (no argument) · `OneOf(words)` (an axis: one bare word, a second different one contradicts it) · `Fields(fields)` (named, optional, non-empty strings, each once across every annotation of the name on the site) · `Free(Repeat)` (its own reader decodes the arguments; the engine judges name, site, and whether a second one is allowed — `Repeat::Once` refuses it, `Repeat::Accumulates` takes it) |
| `Registry<S>` | the specs by name; built from the caller's table, `register` adds one more under the same rule (a taken name is refused — the door for an annotation defined outside the compiler); `suggest` answers an unknown name |
| `Written<'a, P>` | an annotation as written, lowered by the caller: name, arguments (`Word` / `Text` / `Other`, optionally named), position `P` |
| `resolve(&registry, &written, site)` | one walk → `Resolution { resolved, refusals }` |
| `Resolved<'a>` | the values the site states, once each: `word(name)`, `field(name, field)`, `has(name)` |
| `Refusal<'a, P, S>` | one variant per way to fail a spec, carrying what a diagnostic needs |

## The contract

**One walk, both halves.** The values a site states and the annotations it
refused come out of the same resolution. A checker reports the refusals; a
reader takes the values. A reader therefore never decodes an annotation on its
own, and never honours one the checker refused — a refused annotation states
nothing in `Resolved`.

**Suggestions, in order**: a value of an axis written as a name (`fast` →
`float(fast)`), a known name extended with `_…` (`link_name` → `link`), the
closest known name by `edit_distance`.

**First value stands.** A second, different word on an axis is
`ConflictingWords`; a field written again (in the same or another annotation of
the name) is `RepeatedField`; a second free annotation written `Repeat::Once`
is `Repeated`. Either way the first value is the one `Resolved` holds; a
shape-only reader such as `axle_ast::link_symbol` agrees with it on every
program the refusals let through. A free
annotation's reader cannot tell two values apart, so a repeat is refused unless
the annotation declares its values add up (`@derive(Eq)` then `@derive(Hash)`):
a second `@target` would otherwise be a predicate no reader sees.

## Axle's side

`hir_builder::annotation`: `vocabulary.rs` is the table (and the only list of
names, read by the E0011 hint and the LSP completion through
`axle_sema::declaration_annotations`); `site.rs` classifies a declaration into a
`Site`; `members.rs` enumerates the methods' and fields' annotation lists, the
one enumeration `passes::annotation_check` and `passes::target_filter` share;
`resolve.rs` lowers the AST and exposes `check` (the pass
`passes::annotation_check`) and `read` (every lowering that takes a value);
`report.rs` words each refusal — unknown name, missing or unknown axis word,
unknown field E0011; off its sites E0012; malformed or contradictory E0001.

## What the model leaves open

The engine is the first half of an attribute model: what it resolves is read
at lowering and not carried further. The contract admits the rest without
changing — a `Resolved` carried on the HIR node instead of re-read, a `Free`
annotation given a checked shape, and `Registry::register` opened to
annotations a program declares — so every annotation, built-in or not, has one
door and one validation.
