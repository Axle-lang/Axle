# Remove the `const` local-binding keyword — implementation plan

Status: plan only, no code written. Every claim below was checked against the
real source at the cited path/line on `fix/sema-audit-residuals`.

## 0. The decision this plan is built on

Today, verified in `crates/1-frontend/axle_parser/src/statements/variables.rs:37-68`:

- `let x = v;` **always** parses to `Mutability::Mutable` — comment at line 61:
  `// let = mutable; const = immutable`. There is no `let mut` today: it was
  deliberately rejected by commit `0bd41febb` ("forbid redundant `let mut`"),
  which reasoned *"a `let` binding is always mutable and `const` is the
  immutable form, so `let mut x` carries no meaning."*
- `const x = v;` (the "official syntax" path, `parse_variable_decl_inner`,
  `statements/variables.rs:70-120`) parses to `Mutability::Const`.

So this plan is a **reversal** of that prior decision, not a fresh one: `let`
flips from mutable-by-default to immutable-by-default, `let mut` becomes legal
and takes over the "mutable" meaning `let` alone used to carry, and `const` is
withdrawn as a local-binding spelling. `Mutability` (`crates/0-base/axle_common/src/lang.rs:30-39`)
is **not renamed and not restructured** — `Const`/`Mutable` stay exactly as
they are; only which parser token produces which variant changes. This is the
single fact that bounds the blast radius: every sema/codegen site that reads
`Mutability::Const` or `Mutability::Mutable` off an `HirLocal`/`Symbol`/`HirVariableDecl`
keeps working unchanged, because it was never keyed on spelling.

`git grep -n "Mutability::"` returns ~140 hits. All but a handful are
compiler-internal construction of **synthesised** HIR nodes (sema passes
building fresh temporaries, always `Mutable` since they're compiler-owned
scratch slots) — e.g. `hir_passes/drop_insertion/*.rs`, `hir_passes/cse/mod.rs`,
`hir_builder/expr/ctrl/lambda.rs`. None of those read a spelling; they hard-code
the variant they need. They are **out of scope** and not touched by this
change. §3 names the sites that *do* read a user-written `decl.mutability`.

## 1. Lexer / parser

### Keyword token — stays

`Token::Const` (`crates/1-frontend/axle_lexer/src/token.rs:18-19`) and
`kw::CONST` (`token.rs:417`) are **not removed from the lexer**. `KEYWORDS`
(`crates/1-frontend/axle_lexer/src/keywords.rs:25`) keeps `"const"`. Reason:
`Token::Const` is also consumed by struct/class **field** modifiers
(`crates/1-frontend/axle_parser/src/declarations/structs/mod.rs:70`,
`parse_field_modifiers`) — `const` as a field modifier (sibling of `readonly`)
is a *different* grammar position, out of scope (see §1.4), and removing the
token would break it too.

### 1.1 `let` / `let mut` — `statements/variables.rs`

`parse_let_decl` (lines 37-68) hard-codes `mutability: Mutability::Mutable`
(line 61). Change: after consuming `Token::Let`, optionally consume
`Token::Mut` (already a keyword — `crates/1-frontend/axle_lexer/src/keywords.rs:51`,
today only read by `declarations/functions.rs:260` for parameter ownership)
before `expect_identifier()?`. Result:

```
let mut_present = self.match_token(&Token::Mut);
let name = self.expect_identifier()?;
...
mutability: if mut_present { Mutability::Mutable } else { Mutability::Const },
```

The doc comment at lines 38-41 ("There is no `let mut`…") is stale the moment
this lands and must be rewritten in the same commit (CONV-031: no historical
narration — state the current grammar, not what it used to reject).

### 1.2 Local `const` must stop parsing, top-level `const` must keep parsing — the position problem

**The hard part.** `parse_variable_decl_inner` (`statements/variables.rs:73-120`)
and its `parse_variable_modifiers` (lines 21-33, reads `Token::Const` first)
are **one shared function called from three call sites**, verified by
`git grep`:

| Call site | Position | Must accept `const`? |
|---|---|---|
| `declarations/mod.rs:91,123` (`parse_variable_decl()`) | top-level item | **yes** (§4) |
| `statements/mod.rs:95` (`parse_variable_decl()`) | local statement | **no** |
| `statements/loops.rs:226` (`parse_variable_decl_inner()` directly) | `for (…;;)` header | **no** |

`is_variable_decl_start()` (`crates/1-frontend/axle_parser/src/parser/cursor.rs:266-269`)
is the shared predicate all three call to decide "is a var-decl starting
here" — it must **keep** matching `Token::Const` (top-level still needs it).
The rejection therefore cannot live in that predicate; it has to live at the
point each call site turns "yes, a decl starts here" into a parsed node.

**Design:** thread a two-variant context (`DeclPosition::TopLevel |
DeclPosition::Local`, a real enum per CONV-015 — no bare bool) through
`parse_variable_decl` → `parse_variable_decl_inner` → `parse_variable_modifiers`.
`parse_variable_modifiers` only calls `self.match_token(&Token::Const)` when
`position == TopLevel`; at `Local` it instead **peeks** `Token::Const` and, if
present, raises `self.error_hint(ERR_CONST_LOCAL_REMOVED, HINT_CONST_LOCAL_REMOVED)`
(the `error_hint` helper already exists — `parser/recovery.rs:26-28` — no new
parser infrastructure needed) rather than silently falling through to a bare
"unexpected token".

Concretely:
- `declarations/mod.rs:91,123` → `parse_variable_decl(DeclPosition::TopLevel)`.
- `statements/mod.rs:95` → `parse_variable_decl(DeclPosition::Local)`.
- `statements/loops.rs:226` → `parse_variable_decl_inner(DeclPosition::Local)`.

New message constants in `crates/1-frontend/axle_parser/src/messages.rs`
(pattern: existing `ERR_*`/`HINT_*` pairs, e.g. `ERR_EXPECTED_SEMICOLON` /
`HINT_EXPECTED_SEMICOLON` at the top of `recovery.rs`):
```
ERR_CONST_LOCAL_REMOVED = "`const` is not a local-binding keyword"
HINT_CONST_LOCAL_REMOVED = "use `let` for an immutable binding, or `let mut` for a mutable one"
```
No `ErrorCode`/E0xxx is needed — `ParseError` (`crates/1-frontend/axle_parser/src/error.rs:6-13`)
carries `message` + `hint` + `span`, no code field at all, so this is
purely additive text, matching how every other parser-level rejection in this
codebase already reads (`error_hint` has no other caller that mints a code).
This also matches precedent: `abstract`'s removal (grep confirms zero
`Token::Abstract` / zero `"abstract"` in `KEYWORDS` today) left **no** special
diagnostic — `recovery.rs:44` only mentions it in a stale comment about a
synchronize-set that no longer names it. `const` gets a hint here **only**
because its token survives for field modifiers and top-level, so a bare
"unexpected token" would be genuinely confusing (`const` still means something,
just not here) — that asymmetry is the whole justification; it is not a
general policy of adding hints for removed syntax.

### 1.3 Destructuring — `let (a, b) = e;`

`at_destructuring_binding` (`statements/variables.rs:122-134`) and
`parse_destructuring_decl` (lines 136-178) are **statement-only** — verified,
zero call sites in `declarations/mod.rs` (destructuring is not legal at top
level today). So this path is **entirely in scope**, no position-threading
needed:
- `at_destructuring_binding`: today `matches!(peek(), Let|Const) &&
  peek_ahead(1)==LParen`. Change to also recognize `Let, Mut, LParen` (three
  tokens of lookahead: `let mut (`), and stop matching `Const` at all (per §1.2,
  local `const` is gone; destructuring is always local).
- `parse_destructuring_decl`: today `is_const = matches!(peek(), Const)`.
  Change to: consume `Let`, optionally consume `Mut`, `mutability = if
  mut_present { Mutable } else { Const }`. Drop the `Const`-token branch
  entirely (dead once local `const` is gone).

This is a **new capability**: `let mut (a, b) = e;` does not parse today
(confirmed: `at_destructuring_binding` requires `LParen` immediately after
`Let`, so `let mut (` fails the lookahead and falls through to the ordinary
`let`-shorthand path, which then fails on `mut` not being an identifier).
Without this addition, destructured bindings could never be reassigned after
the change — a silent capability loss relative to today, where `let (a, b) =
e;` (bare `let`, today always `Mutable`) permits `a = …` afterwards.

### 1.4 Struct/class field `const` — explicitly out of scope

`parse_field_modifiers` (`declarations/structs/mod.rs:66-94`) parses
`[const] [readonly] [volatile]` on a struct/class field — grammar documented
at `.claude/docs/language/declarations.md:8` (`[visibility] [static] [const]
[readonly] [volatile] name : Type [= value]`). This is a field-mutability
marker, sibling of `readonly`, checked at a completely different sema site
(`crates/2-sema/axle_sema/src/hir_builder/expr/access_grp/lvalue.rs:113`
`enforce_field_writable`, not the local-binding `identifier_lvalue` at line
39-61). **Not a "local-binding keyword" by any reading — untouched.** Its
existence is *why* `Token::Const` cannot be deleted from the lexer (§1, above).
Corpus check: `git grep` finds **zero** samples/stdlib files actually using
`const` as a field modifier (only `readonly`, 5 sites total) — this path is
real grammar, essentially unused in practice, and this plan does not touch it.

### 1.5 `is_variable_decl_start` and `synchronize` — unchanged

`cursor.rs:266-269` keeps matching `Const` (top-level still needs "yes, a decl
starts here" to be true before position-specific handling runs). `recovery.rs:48-73`
`synchronize()` keeps `Token::Const` in its declaration-head resync set — top
level still declares with it.

## 2. AST

`crates/0-base/axle_ast/src/declaration/variable.rs:11` re-exports
`Mutability`/`OwnershipKind` from `axle_common::lang` — **no AST change**.
`VariableDecl`/`DestructureDecl` (`variable.rs:14-52`) keep their
`mutability: Mutability` field unchanged.

Every non-synthetic `match`/`==`/`!=` on `Mutability` across the AST layer
(`crates/0-base/axle_ast/src/visitor/*.rs`, `declaration/tests.rs`) constructs
`Mutability::Mutable` for compiler-synthesized nodes (default-visitor
fallbacks) — none of it is spelling-driven, none of it changes.

## 3. Sema — readers of `Mutability::Const`

The founding fact from §0 applies here at full force: **every sema site below
is correct today and stays correct after the change**, because each reads
`decl.mutability` / `sym.mutability`, never a token spelling. What changes is
only the population of programs that reach `Mutability::Const` — vastly larger
after the flip, since a bare `let` now produces it. That population shift is
the real risk (§10), not these sites' logic.

### 3.1 `hir_builder/stmt/var_decl.rs` — the two load-bearing reads (as named in the task)

**Range binding**, lines 119-149. `carries_range = matches!(decl.mutability,
Mutability::Const) || rebind == Rebind::Never`. Two independent proofs of "this
value cannot change before it's read again": declared immutability, or
AST-level proof no statement in the body ever re-binds the name
(`hir_builder/rebound.rs`, `Rebind::Never`). **No logic change** — a plain
`let` that is provably never rewritten already gets range-tracking via the
`Rebind::Never` arm (this exact mechanism shipped in the current `[Unreleased]`
CHANGELOG entry, "A `let` the body never writes carries its initialiser's
value…" — CHANGELOG.md:39-48). After this plan, `Mutability::Const` covers
*every* immutable `let`, which is a strict superset of what `Rebind::Never`
already proved for a subset of them — this arm becomes true more often, not
differently. Comment at lines 124-129 says "a `const` — sema rejects every
reassignment through `Mutability::Const`" — reword in the same commit (CONV-031):
the mechanism is unchanged, but "a `const`" no longer names the surface
spelling that triggers it.

**`const_bool_locals` recording**, lines 150-158. `if matches!(decl.mutability,
Mutability::Const) { … const_bool_locals.insert(local, bool_value) }` — feeds
`hir_builder/expr/ctrl/match_expr/pattern_lower.rs`'s bool-match exhaustiveness
proof (a match on two `const bool`s named `YES`/`NO` covers `true`/`false`
without a `_` arm — sample: `tests/samples/compile_pass/control_flow/
match_bool_local_const_exhaustive.axle`). **No logic change** — reads the same
field. Comment at lines 150-153 ("`const` only… a never-written `let` is not
one of them") is now imprecise in the same way and needs the same reword: it's
"a declared-immutable binding", not "a `const`". The *population* this now
covers is every plain `let` with a literal bool initializer — before, it
required opting in with `const`; after, it fires by default. This is safe (it
only ever *adds* exhaustiveness proofs, never removes one), but is a nice
compile-time win worth noting in the CHANGELOG (§8): more bool matches over a
plain `let` become provably exhaustive for free.

### 3.2 `hir_builder/expr/access_grp/lvalue.rs` — the reassignment refusal (E0004)

`identifier_lvalue` (lines 39-61): `if matches!(sym.mutability,
Mutability::Const) { ctx.err(SemanticError::immutable_assignment(name, span)) }`
— `crates/2-sema/axle_sema/src/error/msg/name.rs:117-120`, code **E0004**,
message `"Cannot assign to immutable variable '{name}'"` (no "const" in the
wording — no message change needed). **No logic change.** Comment at line 50
("Reject writes through a `const` binding") — reword (CONV-031): "Reject
writes through an immutable binding".

### 3.3 `hir_builder/expr/ctrl/match_expr/pattern_lower.rs` — `ConstEq` (see §10, risk #1)

`const_value_ref` (lines 178-206): a bare identifier in pattern position that
resolves to a scope symbol with `mutability == Mutability::Const` — or to a
top-level global, unconditionally, since globals have no non-const form (§4)
— becomes a `HirPattern::ConstEq` (equality test) rather than a fresh
binding.

Left alone this is not "no logic change": the *population* the local branch
reaches goes from "names the author declared `const`" to "every immutable
`let` in scope", which after commits 1-4 is nearly every `let` in the corpus.
Per §10's decision, **the local branch is deleted**: `const_value_ref`
resolves through `ctx.naming.ids.lookup_global` alone, a name that resolves
to a local is always a fresh binding, and the `sym.mutability !=
Mutability::Const` test goes with the branch it guarded.

The comment block (lines 159-177) is rewritten in the same change and not
after it. It justifies the mutability test by the hazard it prevents — "a
local `let` is genuinely rebindable and turning one into a comparison would
be silent" — which is exactly the guard being removed; leaving the paragraph
would tell the next reader a protection exists where none does. What replaces
it states the rule that holds: a pattern identifier compares only against a
global, and the ALL_CAPS convention is what makes that readable at the arm.

### 3.4 `hir_passes/const_fold.rs` — literal substitution

`record_const_local_binding` (lines 240-269): `declared_const =
matches!(d.mutability, Mutability::Const)`; qualifies alongside
`proven_unwritten` (the `Rebind`-style HIR-level proof, computed elsewhere and
passed in as `never_written`). **No logic change** — same "declared immutable
OR proven never written" pair as §3.1. Doc comment lines 232-239, 248-251 name
"`const`" and need the same reword.

### 3.5 Everything else `git grep -n "Mutability::"` finds in `crates/2-sema/`

Scanned in full (~140 hits). Every remaining hit either: (a) constructs a
compiler-synthesized `HirLocal`/`Symbol` inline with a hard-coded variant
(the vast majority — `hir_passes/*`, `hir_analyses/*`, `hir_checks/*`), or
(b) is one of the four sites above. None needs a logic change. `hir_analyses/
loop_bounds_hoist/forof.rs:51`'s comment ("stamped … `Mutability::Const`, so
the const-assignment check … rejects any [write]") is worth a pass for
wording alongside §3.1-3.4 but is not load-bearing to re-verify — it's citing
the same E0004 mechanism as §3.2.

## 4. Top-level `const` — out of scope, unchanged

**Evidence it is a different construct, already unified with `let`:**

`preregister_ids.rs::on_variable` (`crates/2-sema/axle_sema/src/hir_builder/
passes/preregister_ids.rs:352-378`) handles every top-level `DeclarationKind::Variable`
identically — it calls `eval_global_const` (`hir_builder/passes/
global_const_eval.rs:34-64`) and pushes a `HirGlobal`
(`crates/0-base/axle_hir/src/program/type_def.rs:416-422`) **without ever
reading `v.mutability`**. `HirGlobal` has **no mutability field at all** — no
runtime storage, sema evaluates the initializer to a `HirConstValue` and
codegen inlines it at every use site (confirmed by
`.claude/docs/language/declarations.md:138`, "constants carry no runtime
storage"). So today, a top-level `let SCREEN_W = 960;` and a top-level `const
SCREEN_W = 960;` are **already fully synonymous** — both become the same
immutable global, both accept `pub`, both require a constant initializer
(E0720 if missing/non-constant). This is independently confirmed:
`tests/programs/*` (168 top-level `const` lines across 21 files, **zero**
local ones — a real corpus that only ever uses the top-level form) and
`.claude/docs/language/declarations.md:126-145` ("Top-level constants",
documents both spellings as the same feature).

**Conclusion: top-level `const` is not touched by this change.** Both `const`
and `let` keep parsing at top level (`declarations/mod.rs`'s `parse_variable_decl(DeclPosition::TopLevel)`,
§1.2), keep meaning "immutable global", and neither spelling's user-facing
behavior changes. This also means no doc/CHANGELOG text is needed to explain
"why does top-level `const` still work" beyond noting it explicitly, since
nothing about it moved.

**One new gap this change opens, requiring a decision:** once `let mut` is
legal grammar (§1.1) and `parse_variable_decl` is shared with `TopLevel`
(§1.2), `let mut G = 5;` becomes **syntactically legal at top level** for the
first time. `on_variable`/`eval_global_const` still silently ignore
`mutability` — so it compiles, produces an ordinary inlined-constant
`HirGlobal` exactly like `let G = 5;`, and the `mut` is dropped with zero
diagnostic. This mirrors existing, already-shipped behavior: `is_shared` /
`is_volatile` on a top-level `VariableDecl` are *also* silently dropped by
the same function today (verified: `eval_global_const`'s signature reads only
`v.var_type`/`v.initializer`/`v.name`, never `v.is_shared`/`v.is_volatile`) —
so `shared G = 5;` at top level already compiles and silently drops `shared`
today, with no prior complaint on record. Given that precedent, **this plan
does not mandate a new diagnostic**, but flags it as the natural next
`E0007`/`E0011`/`E0012`/`E0020` candidate (free slots per
`.claude/docs/errors/catalogue.md`'s "Numbers that are not slots" table) if a
reviewer decides silent-drop is acceptable for `shared`/`volatile` but not for
`mut` — `mut` carries a much stronger, specific promise ("this will be
reassigned") than the other two. **Decision needed from @architect/@reviewer;
not resolved by this plan.**

## 5. Stdlib and samples — corpus census

Counts via `git grep`, `.axle` files only. "Local" = a `const`/`let` line
inside a function/method body (statement position); "top-level" = column-0
(optionally `pub`-prefixed) file-scope declaration.

| Directory | Files w/ `const` | Total `const ` lines | Top-level (col 0) | Local (indented) |
|---|---|---|---|---|
| `crates/5-stdlib/` | 24 | 279 | 51 | 228 |
| `tests/samples/` | — | 47 | 23 | 11 (+ some inside `compile_fail` fixtures whose whole *point* is the `const` keyword — see below) |
| `tests/programs/` | 21 | 168 | 168 | **0** |
| `docs/src/` (prose + code fences) | 9 | — | — | mixed, see §7 |

Caveat, verified directly (`crates/5-stdlib/axle_stdlib/axle/collections/
hashmap.axle:60-65`): stdlib indentation is **one level per method body**
(4 spaces), not one level per class + one per method — a naive "leading
whitespace" split is unreliable in general (a field-level `const` inside a
class would indent the same as a local `const` inside a top-level `fn`).
**In practice this corpus has no field-level `const` sites at all** (§1.4) —
confirmed by spot-checking `hashmap.axle`'s field list (`meta`, `keys`,
`values`, `cap`, `mask`, `len`, `tombstones` — all bare, no modifiers) and by
the near-total absence of `readonly` (5 hits total across the whole corpus,
its only sibling grammar). So the mechanical rewrite below is safe by
inspection for the current tree, but **the rewrite tool must not rely on
indentation** — it should walk the real AST (e.g. a throwaway pass built on
`axle_parser`, or `cargo run -p axle_cli -- build <file> --emit=ast` diffed
against a rewritten source) and only touch a `const` that heads a *statement*
(`StatementKind::VariableDecl`/`Destructure`), never a `DeclarationKind::Variable`
(top-level) or a struct/class field. A blind `sed 's/\bconst\b/let/'` would
also rewrite top-level constants, which must NOT change spelling (§4)
even though the rewrite is semantically inert there.

### Mechanical rewrite rule (per local site)

- `const NAME : T = init;` → `let NAME : T = init;` (the common case: every
  local `const` found in `crates/5-stdlib/` and `tests/programs/**` — none of
  them are ever reassigned, since `const` reassignment is a hard parse-then-sema
  error today, so this is representation-preserving by construction: nothing
  that compiled today, compiles differently tomorrow via this specific
  rewrite. Immutable stays immutable, just spelled `let`.
- `const (a, b) = e;` → `let (a, b) = e;` (destructuring, §1.3) — same
  argument.
- A local binding that is `Mutability::Mutable` today (plain `let`, reassigned
  somewhere in the body) → `let mut NAME = init;` — this is the rewrite that
  is **not** a no-op for the reader and is the bulk of the diff, since most
  `let`s in the corpus are ordinary mutable loop counters/accumulators that
  never used `const` and don't need to start now. Every existing plain `let`
  that the body *does* reassign must gain `mut`, or the corpus stops
  compiling outright (E0004 on the first reassignment) — this is not optional
  cleanup, it is required to keep the corpus compiling, and it touches far
  more lines than the `const`→`let` renames do. A parser-driven audit (`for f
  in **/*.axle: axle_cli build f --emit=hir` and diff `Mutability` per local)
  is the only reliable way to enumerate exactly which `let`s need `mut`,
  since "is this local ever reassigned" is exactly `rebound_names`'
  (`hir_builder/rebound.rs`) own question — reuse that logic (or its AST-level
  twin) as the rewrite tool's oracle rather than re-deriving it by eye.

### Samples needing care beyond the mechanical rule

`tests/samples/compile_fail/**` samples whose entire *point* is the `const`
keyword's behavior need a **semantic** edit, not a blind rename — see §8.

## 6. Diagnostics

| Code | Change |
|---|---|
| E0004 (`immutable_assignment`) | No wording change (§3.2) — reachable population grows (every unreassigned plain `let mut`-less binding now qualifies as "immutable" the same way `const` did), but the message never named "const". |
| E0720 (top-level missing/non-const initializer) | No change — top-level untouched (§4). Catalogue text ("A top-level global (`const` / `let`) …") stays accurate as-is. |
| — (new) `ERR_CONST_LOCAL_REMOVED` / `HINT_CONST_LOCAL_REMOVED` | New parser-level `ParseError` with hint (§1.2) — **not** an `ErrorCode`/E0xxx, `ParseError` has no code field. |
| — (open) top-level `let mut` | See §4 — not resolved by this plan; candidate free slots E0007/E0011/E0012/E0020 if a reviewer wants it diagnosed rather than silently dropped. |
| — (unchanged) E0754/E0755 (`let (a,b) = e` destructure errors) | Messages already say "let" generically (`error/msg/tuple.rs`) — no wording tied to `const`. |

No E0xxx becomes unreachable: nothing in the current catalogue is keyed on
"was this declared with the `const` keyword" as opposed to "is this
`Mutability::Const`" (verified across §3's four sites) — the mapping from
surface spelling to semantic fact was already indirect, which is exactly why
none of sema needed to change.

## 7. Docs

### `.claude/docs/` — verified by direct read, edit required

- **`.claude/docs/language/declarations.md`** — the primary page. §"Variable
  declarations" (lines 77-122) is written entirely around "`let`
  mutable / `const` immutable" and must be rewritten to "`let` immutable /
  `let mut` mutable"; the `### const semantics` subsection heading and its
  four bullets (95-112) become `### Immutable-by-default semantics` (or
  similar) describing the same four properties keyed off "an immutable `let`"
  instead of "a `const`"; the worked example (114-122) rewrites `const limit`
  → `let limit`. §"Top-level constants" (124-145) is **unaffected** (§4) but
  gains one sentence noting `let`/`const` remain synonyms there specifically
  because local `let` no longer is. Modifier table row for `const` (line 51)
  narrows to describe the field-modifier meaning only (§1.4), since the
  binding meaning is gone.
- **`.claude/docs/sema/lowering/match-lowering.md`** — the `ConstEq` design
  doc (lines 32, 84-123, 212, 254). Needs the heaviest rewrite of any doc page:
  its own prose already flags the mechanism as keyed on declared immutability
  ("Name resolving to a `const`… A mutable `let`/`var`…", line 89-92) — update
  every "const" to "immutable `let`" and add the risk callout from §10 (this
  is the page a future reader most needs to be warned).
- **`.claude/docs/language/enums-and-matching.md`** — lines 22, 41, 147, 151:
  same `ConstEq` feature documented a second time for the enums audience;
  same rewrite.
- **`.claude/docs/language/types.md`** — lines 131, 137, 187: narrowing-cast
  range tracking (§3.1/3.4) and destructuring (§1.3) — reword "follows a
  `const`" → "follows an immutable `let`"; the `const (a, b) = …` example
  (187) → `let (a, b) = …` / add `let mut (a, b) = …`.
- **`.claude/docs/sema/lowering/int-eval.md:45`** — "References to a `const
  NAME`" → "an immutable binding".
- **`.claude/docs/lsp/lints.md`**, **`.claude/docs/lsp/capabilities.md`** —
  the `axle.prefer-const` lint (§ below) is renamed/re-pointed; both pages'
  prose and the `let` → `const` code-action description need to become
  "consider dropping `mut`" / a `let mut` → `let` edit.
  `.claude/docs/lsp/capabilities.md:34,63` name the lint/action explicitly.
- **`.claude/docs/fmt/README.md:68`** — "live as `const`s" — check in context;
  likely needs the same rename as the formatter itself (§ below).
- **`.claude/docs/language.md:33`** — the one-line summary of
  `declarations.md`'s contents ("`let` / `const`") → "`let` / `let mut`".

### `.claude/docs/` — grep hit, verify-only (not expected to need edits)

The remaining 40 pages `git grep -lw "const" -- '.claude/docs/**'` finds are
almost entirely Rust-internal `const FOO: T` (codegen labels/thresholds,
`axle_common::limits`) or generic English "constant" prose unrelated to the
Axle surface keyword: `codegen/optimization/const-div.md`,
`codegen/types/labels.md`, `memory/tiers/{heap,huge-alloc,stack}.md`,
`simd/*.md` (SIMD "const" = compile-time-constant lane index, a different
sense — E0716/E0727 territory, unrelated), `overview/introspection.md`
("no-const-fold" is a codegen optimization pass name), `runtime/modules/
concurrency.md`, `gpu/runtime-abi.md`, `sema/pipeline/config.md`,
`sema/transforms/*.md`. **Each should get a one-line grep-and-glance pass in
the same commit that does the doc sweep above, but none is expected to name
the local-binding keyword** — flagging here so the sweep is exhaustive rather
than re-deriving this list from scratch.

### `docs/src/` (user-facing, rendered by `web/`) — verified by direct read

- **`docs/src/language/tour.md`** — lines 187, 193-194, 212-215, 457, 732: the
  "Variables" section's own worked examples and prose ("Prefer `const` for any
  binding you don't intend to mutate"). Full rewrite to `let`/`let mut`,
  including the destructuring line 457 (`const (lo, hi) = bounds();`).
- **`docs/src/language/pattern-matching.md`** — lines 165-187, the
  "Const-equality patterns" section (§10 risk, user-facing half) — rename
  section, rewrite the `classify` example's three `const` locals to `let`,
  reword "if the name resolves to a `const` in scope" → "an immutable `let`".
- **`docs/src/language/enums.md:351`** — table row referencing `const`
  integers for interop — verify wording still reads correctly with `let`.
- **`docs/src/language/concept-index.md:19`** — index entry `` `const`
  (immutable binding) `` → `` `let` (immutable binding) ``, link target
  unchanged.
- **`docs/src/language/conventions.md:39`** — style-guide example, rewrite.
- **`docs/src/getting-started/projects.md:80`** — a top-level `const
  SCREEN_W` example — **unaffected** (§4), verify only.
- **`docs/src/getting-started/editor.md:51,53`** — the LSP lint description
  ("a `let` that's never reassigned gets a 'consider `const`' hint… `let` →
  `const`") — must flip to describe the new lint direction (§ below).
- **`docs/src/errors/errors.md:114`** — E0720 row, top-level only —
  unaffected (§4), verify wording still parses ("Top-level `const` / `let`").
- **`docs/src/vectorisation/simd.md:185,186,308`** — "const" = compile-time
  constant argument, unrelated sense — verify-only, no edit expected.

## 8. Guards — samples to add / flip / retire

All paths relative to repo root, all verified to exist (or verified absent)
by direct read.

1. **`tests/samples/compile_fail/variables/let_mut_redundant.axle`** — today
   pins the *old* rule (`let mut x = 0;` is a parse error). After this
   change it must **compile and run** — move it to
   `tests/samples/compile_pass/variables/` (or fold into an existing
   mutability sample), asserting `x` is readable/writable. Red without the
   fix: today this file is *supposed* to fail parsing, so if left in
   `compile_fail` post-change it stays green for the wrong reason (masking
   that `let mut` never actually started parsing) — moving it to
   `compile_pass` is what makes the corpus red without the parser change.
2. **`crates/1-frontend/axle_parser/src/statements/tests.rs:61-84`** —
   `test_parse_let_mut_rejected` (asserts `parser.parse_statement().is_err()`
   for `"let mut x : i32 = 0;"`) must flip to assert `is_ok()` and that the
   parsed `VariableDecl.mutability == Mutable`.
   `test_parse_let_plain_still_mutable` (asserts `Mutability::Mutable` for
   plain `"let x : i32 = 0;"`) must flip to assert `Mutability::Const` and be
   renamed (`test_parse_let_plain_is_immutable` or similar — CONV-032 naming
   states the expected result, and "still mutable" becomes false).
3. **New compile_fail sample**, e.g.
   `tests/samples/compile_fail/variables/const_local_removed.axle` —
   `fn main() : i32 { const x : i32 = 0; return x; }` — pins the new
   `ERR_CONST_LOCAL_REMOVED` parser rejection (§1.2). Red without the fix:
   today this **compiles** (that's the whole point — `const` is legal there
   today), so this sample only goes red once local `const` is actually
   rejected.
4. **`tests/samples/compile_fail/functions/const_reassignment.axle`** —
   `const PI : f64 = 3.14; PI = 6.28;` → rewrite to `let PI : f64 = 3.14; PI
   = 6.28;`. Stays `compile_fail`, same E0004, same guard — only the spelling
   of what's being pinned changes. This is the direct replacement guard for
   "plain `let` is immutable and rejects reassignment", which today has no
   dedicated sample (today's analogous case doesn't exist, since plain `let`
   is mutable).
5. **`tests/samples/compile_fail/types/narrowing_cast_proven_local_out_of_range.axle`**
   (`const x : i32 = 300; …`) — after the mechanical rewrite (§5) this becomes
   textually identical in intent to its sibling
   `narrowing_cast_proven_let_out_of_range.axle` (already `let x : i32 = 300;`,
   relying on the `Rebind::Never` proof, §3.1). **Retire the `_local_` sample**
   (delete it) rather than let two compile_fail fixtures pin the same fact —
   CONV-034 treats the samples as ground truth, not as a growing pile;
   a duplicate earns nothing. If a reviewer wants to keep coverage of the
   *declared-immutable* proof path distinctly from the *proven-never-written*
   path (they are two different code paths converging on the same
   `carries_range` bool, §3.1), repurpose this file into a `let mut` case
   that must **not** be caught (the range invalidates on the reassignment) —
   that is new coverage the corpus doesn't have today.
6. **`tests/samples/compile_pass/control_flow/match_const_pattern.axle`**,
   **`match_bool_local_const_exhaustive.axle`** — mechanical rewrite
   (`const` → `let`, §5's first rule), stay `compile_pass`, same assertions.
   These are exactly the "risk #1 done right" case (§10) — same program,
   same meaning, only reachable via `let` now.
7. **`match_bool_module_const_exhaustive.axle`** — top-level `const`s,
   unaffected (§4), verify-only.
8. **New compile_pass sample** for `let mut (a, b) = e;` (§1.3) — no existing
   sample exercises a mutable destructured binding (today it's impossible to
   write). Add one under `tests/samples/compile_pass/variables/` asserting
   both names are reassignable afterward.
9. **Two new `compile_pass` samples** for the pattern-position rule §10
   settles, and both are needed — either alone passes on a wrong
   implementation:
   - an arm naming an enclosing local **binds** it, asserted by exit code,
     with a following arm proven reachable (red today: the arm compares);
   - an arm naming a top-level constant still **compares**, so deleting the
     local branch cannot be over-applied to the global one.

## 9. Ordered commit plan

Each commit compiles and passes `cargo test --workspace` + `test_watchdogs.sh`
on its own (CONTRIBUTING.md's definition of done applies to each, not just
the last).

1. **Parser: `let mut`.** §1.1 — `parse_let_decl` gains `mut`. Flip
   `test_parse_let_mut_rejected` / rename+flip
   `test_parse_let_plain_still_mutable` (§8.2). Move `let_mut_redundant.axle`
   to `compile_pass` (§8.1). At this point plain `let` is **still**
   `Mutable` (nothing reads `mut_present` for the "absent" branch yet is
   wrong) — wait, this commit *is* the one that changes the absent-branch
   default too, since both live in the same `if`/`else` (§1.1) and cannot be
   split without an intermediate state where `let` means neither cleanly.
   This commit is therefore the one true breaking-change commit; the ones
   after it are corpus repair. `cargo test -p axle_parser` is green in
   isolation (parser-only), but **the whole corpus (stdlib, samples,
   programs) goes red** the moment this lands, since every un-`mut`ed
   reassigned `let` now fails E0004 sema-side. This is unavoidable — see the
   note below.
2. **Corpus repair, stdlib.** §5's third rule — add `mut` to every
   `crates/5-stdlib/**/*.axle` local `let` the AST-driven audit finds
   reassigned. `cargo build -p axle_stdlib` (and the four-staticlib build,
   CLAUDE.md's gotcha list) must succeed before any later commit, since
   `axle_cli` embeds stdlib bitcode at build time.
3. **Corpus repair, `const` → `let`/`let mut` rewrite (mechanical +
   `mut`-audit), stdlib + samples + programs.** §5's first two rules, plus
   the reassigned-`let` sweep for `tests/samples/**` and `tests/programs/**`
   this time. Includes §8 items 4-7 (guard content rewrites). At the end of
   this commit local `const` is **unused** in the corpus but still parses
   (§1.2 not yet landed) — an intentional intermediate state so the corpus
   compiles throughout.
4. **Parser: reject local `const`.** §1.2 — position-threading + the new
   `ERR_CONST_LOCAL_REMOVED` hint. Add §8 item 3 (the new compile_fail
   sample). §1.3 (`let mut (a, b)`) and §8 item 8 land here too — same
   parser file, same commit, since they're both `statements/variables.rs`
   edits gated on the same local/top-level split.
5. **Sema comment sweep.** §3.1-3.4's stale "const" comments (no logic
   changes — pure CONV-031/CONV-029 hygiene, isolated so it never mixes with
   a behavior-changing diff).
6. **LSP.** Rename `PREFER_CONST` → e.g. `PREFER_IMMUTABLE`
   (`crates/6-tools/axle_lsp/src/lints.rs:25,91-99`) and flip the direction:
   flag a `let mut` local that `slot_class == Direct` **and** is never
   actually reassigned (the `Usage.let_locals` set already tracks
   `Mutability::Mutable` locals exactly — line 118-127 — so the detection
   logic is unchanged, only the message ("is never reassigned — consider
   removing `mut`") and the fix direction flip). `code_actions.rs:86-113`
   `prefer_const_action` becomes a "drop `mut`" rewrite instead of a
   `let`→`const` rewrite (`kw::LET` search stays; the target token becomes
   `kw::MUT` — check `kw::MUT` exists in `token.rs`'s `kw` module, add it if
   not, mirroring `kw::LET`/`kw::CONST`). `hover_keyword.rs:95,96,108`,
   `completion/snippets.rs:52-57`, `axle_mcp/src/introspect/ast.rs:21-29`
   (rename `"const"`/`"let"` → `"let"`/`"let mut"`), `axle_mcp/README.md:100`.
   Update `crates/6-tools/axle_lsp/tests/lints.rs` (renamed constant + flipped
   fixture) in the same commit.
7. **Formatter.** `crates/6-tools/axle_fmt/src/lower/decls.rs:195-244`
   (`var_decl_doc`, `destructure_doc`) — print `Const` as `let` and `Mutable`
   as `let mut` (dropping the `const`/`let` branch). `aggregates.rs:164`
   (struct-field printer) is untouched — different `Mutability` reader, §1.4.
8. **Docs sweep.** §7 in full — `.claude/docs/` "edit required" list first
   (it's read *before* code per CLAUDE.md's own rule, so it should be true
   again as soon as possible after commit 4), then `docs/src/`, then
   CHANGELOG (§ below).
9. **CHANGELOG.** One `### Breaking` entry on `[Unreleased]`, written for a
   language user, in the style of the existing entries at CHANGELOG.md:39-48
   (which already narrates a closely related rule change and is the right
   voice/length to match):

   > **`let` is immutable; `let mut` is the mutable spelling. `const` is no
   > longer a local-binding keyword.** `let x = 0; x = 1;` compiled; it is
   > now **E0004**, the same diagnostic `const` always raised. Write `let mut
   > x = 0;` for a binding you intend to reassign. Every existing `const x =
   > …` still compiles unchanged as `let x = …` (drop the word). A bare name
   > in `match` pattern position that resolves to *any* immutable `let` in
   > scope — not just one declared `const` — is now a constant-equality test
   > rather than a fresh binding (`match c { SPACE => … }` compares against
   > `SPACE`'s value); a name intended as a fresh binding that happens to
   > shadow an outer immutable `let` now needs a different name, or a `mut`
   > on the outer binding. Top-level `const NAME = …` / `let NAME = …` are
   > unchanged — both remain the way to declare a global constant.

## 10. Risk list — what silently changes meaning, not what fails to compile

This is written in the order the risk should be read, most dangerous first.

### Risk 1 — `ConstEq` match patterns: a shadowing `let` silently stops binding (CRITICAL)

`hir_builder/expr/ctrl/match_expr/pattern_lower.rs:40-58` (§3.3): a bare
identifier in match-arm pattern position that resolves to an in-scope
`Mutability::Const` symbol becomes an **equality test** against that
binding's value, not a fresh (irrefutable) binding. Today this only fires for
a name the author explicitly wrote `const` for — a deliberate, visible opt-in
at the declaration site, immediately next to the match. After this change,
it fires for **every immutable `let` in scope**, which after commits 1-4 is
most `let`s in any given function (mutable ones now need `mut`, which is the
minority in most code).

**Concretely:** any program that writes

```axle
let cmd = readLine();
...
match parseToken(input) {
    cmd => { ... }   // author meant: bind the parsed token as `cmd`, shadowing
    other => { ... }
}
```

compiles both before and after this change, but changes **which branch runs**
for every input, silently: before, `cmd` in the arm is a fresh binding
(irrefutable, always taken, `other` unreachable but sema doesn't prove that
statically so no diagnostic fires either way — it's just dead code nobody
notices); after, `cmd` in the arm is an equality test against the *outer*
`cmd`'s value, so the arm only fires when the parsed token happens to equal
whatever the user typed as a command name, and `other` becomes reachable and
usually taken. **No compiler diagnostic distinguishes these two programs
before and after — same source, two different meanings, both compile.**

This is a real, not hypothetical, name-collision risk: match arms
conventionally reuse short, meaningful names (`x`, `n`, `cmd`, `key`,
`value`), and so do enclosing lets. `git grep` across the corpus for existing
collisions of this shape did not surface one in the current stdlib/samples/
programs tree (spot-checked `match_const_pattern.axle`'s siblings — all use
`SPACE`/`TAB`/`NEWLINE`-style ALL_CAPS names distinct from any local), which
means **the corpus is silent on this today only because `const` was rare and
deliberately named**, not because the hazard doesn't exist. It becomes live
the moment a codebase written for the *old* rule (plain `let` = fresh binding
always safe to reuse in a match arm) is compiled against the *new* one.

**Decided: (b), restrict `ConstEq` to top-level globals.** A bare identifier in
match-arm position compares only when it resolves to a global; a name that
resolves to a *local* binding is always a fresh binding, whatever its
mutability. One rule, readable at the arm without knowing what is in scope
above it.

Why this one and not "accept it": the hazard is not that a program stops
compiling, it is that the same source compiles before and after and runs a
different branch. There is no diagnostic on either side, so nothing tells the
author which of the two programs they wrote. Removing a keyword should not be
able to do that, and the alternative that keeps the feature — an explicit
disambiguator in pattern position, Rust's answer — is a grammar change well
outside a keyword removal.

It costs the comparison against a *local* constant, which is the feature whose
keyword is being removed anyway. It costs nothing the corpus uses: every
constant-pattern sample in the tree names a top-level `SPACE` / `TAB` /
`NEWLINE`-style global, which is the idiom the rule keeps.

What it changes in this plan:

1. **`pattern_lower::const_value_ref` loses its local arm.** The
   `ctx.fn_ctx.scope.lookup(name)` branch — the one whose `sym.mutability !=
   Mutability::Const` test is about to stop discriminating anything — is
   deleted, and the function resolves through `ctx.naming.ids.lookup_global`
   alone. Its doc comment is rewritten with it: the paragraph justifying the
   mutability test names a guard that no longer exists, and a justification
   that outlives its mechanism is worse than none.
2. **Two guards, not one.** A `compile_pass` sample asserting by exit code that
   an arm naming an enclosing local *binds* (and that the arms below it are
   reachable), and a second asserting that an arm naming a top-level constant
   still *compares*. The pair is what makes the rule falsifiable in both
   directions; either alone passes on a wrong implementation.
3. **The CHANGELOG carries it under Breaking, in the user's words** — not
   "`const` was removed" but "a match arm naming a local binds it; only a
   top-level constant compares". The keyword is the mechanism, this is the
   behaviour someone's program depends on.

The design question underneath — whether an identifier should switch between
*bind* and *compare* on the strength of scope at all — is answered "no, for
locals" here and stays open for globals, where the ALL_CAPS convention carries
the distinction by eye rather than by grammar. Reopening it means the explicit
disambiguator, and that is a language change with its own plan.

### Risk 2 — the reassigned-`let` sweep is large, silent, and easy to under-audit

Commit 1 (§9) breaks every local `let` that is reassigned anywhere in its
body and doesn't get `mut`. This is **not** a small mechanical diff like the
`const`→`let` rename (§5) — it requires knowing, per binding, whether the
body ever writes it, which is exactly `rebound_names`'s question
(`hir_builder/rebound.rs`) computed today at the AST level for a different
purpose. A textual "does this name appear on the LHS of `=` anywhere in the
function" heuristic will both over- and under-fire: over, on a name that's
shadowed in a nested block (a different binding, same name, doesn't need
`mut` on the outer one); under, on `+=`/`++`/`--`/`&x` (§0's `rebound.rs`
docs: all four count as a rebind, none is a literal `=`). The corpus-repair
commits (2-3) must reuse the compiler's own answer (e.g. compile each file at
each stage and read the E0004s back, or drive the rewrite off `axle_hir`'s
`Mutability` after a first speculative all-`Const` pass) rather than a
grep-based `mut`-inserter, or the repair will itself introduce either false
E0004s (over-cautious `mut` insertion is harmless, just noisy — safe
direction) or missed ones that fail the build (safe direction, loud) — the
dangerous direction would be a heuristic that inserts `mut` somewhere it
isn't needed *and* also somehow suppresses a real one, which a pure
LHS-of-`=` scan does not do. Net: this is more a schedule/cost risk (large,
easy to get slow, not easy to get silently wrong) than a correctness risk,
but it's the single largest line-count item in the whole plan and worth a
reviewer's attention before starting §9 commit 2.

### Risk 3 — the `Rebind::Never` / `Mutability::Const` range-tracking overlap changes performance, not correctness, in a way nobody will notice happened

§3.1: once a plain immutable `let` reaches `Mutability::Const` (rather than
relying on `Rebind::Never`'s separate proof), the two mechanisms produce
identical bounds-analysis results for the immutable case — but the
**codepath** that got there differs, and `Rebind::Never`'s own doc
(`rebound.rs:25-35`) is explicit that it's a conservative, name-based,
AST-level, function-local approximation ("two bindings that share a name in
sibling scopes share an answer"), while `Mutability::Const` is an exact,
per-binding, type-level fact. Nothing breaks, but any future perf work that
assumes "everything reaching `carries_range` came through the exact
`Const` check" (rather than the possibly-approximate `Rebind::Never` one)
would now be wrong less often, silently — a latent assumption worth a comment
where the two are combined (`var_decl.rs:140-141`) so nobody "cleans up" the
`|| rebind == Rebind::Never` arm believing it's now redundant. It is not:
`Rebind::Never` still matters for a `let mut` that the body happens not to
reassign (mutable declaration, unwritten in practice) — that case is
`Mutable`, not `Const`, and only `Rebind::Never` proves its range.

### Risk 4 — the LSP "prefer const" lint's silent absence during the migration window

Commit 6 (§9) flips the lint's direction. Between commit 1 (breaking change
lands) and commit 6 (LSP catches up), a live editor session reports **no
lint at all** for a `let mut` binding that never needed `mut` — the *old*
lint (`axle.prefer-const`, "consider `const`") no longer fires (nothing is
`Mutable`-by-default anymore to flag), and the *new* one doesn't exist yet.
This is a documentation/sequencing note, not a correctness risk: as long as
commit 6 lands in the same release as commit 1, no released version ever
ships the gap. Flagging so the commits aren't reordered or split across
releases by whoever executes this plan.

### Risk 5 — `axle_mcp`'s `mutability_tag` string is a stable-looking API that isn't

`crates/7-dev/axle_mcp/src/introspect/ast.rs:17-29`'s doc comment claims
"the one place the keyword survives" — after this change that's no longer
true in the sense the comment means (it used to mirror the source spelling
1:1; after this change `"let"`/`"let mut"` are synthesized labels, not
literal keyword text, since `"let mut"` is two tokens and the tag returns one
string). Any external tool consuming this MCP introspection output that
pattern-matches the string `"const"` (none found in-repo, but this is a dev
tool surface, not a compiler one, so external consumers are plausible and
unauditable from here) silently stops matching instead of erroring. Low
probability, called out because it's the one site in this whole sweep where
"rename the string" has a consumer this plan cannot see.
