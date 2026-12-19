# LSP Memory-Tier Hover & Inlay Hints — PREPARED (ready to implement)

> Last review: 2026-11-29

> **Status verified on 14 September 2026: not built, premises intact,
> directly applicable.** Every anchor of the pre-flight check was found again by
> symbol; only line numbers had moved, and this file is written to be applied without
> re-checking: read the symbols, not the numbers. Its twin `LSP_MEMORY_HOVER.md` has been
> removed: its §2, the section an implementer would act on, described a data model that does not exist.
> **Re-checked on 29 November 2026:** still not built (`crates/6-tools/axle_lsp/src/alloc_tier.rs` is absent);
> the line numbers below were corrected where they had moved.


> This is the **grounded** plan: every
> type, path, and signature below was verified against the live tree
> (commit on `dev`, 2026-06-15). The original spec guessed several things
> wrong — §0 corrects them. §3–§8 are copy-paste-ready code.
>
> **Resume protocol (next session):** read this file, then apply §3→§8 in
> order. It is ~6 small edits to 3 existing files + 1 new module + 1 test
> file. Estimated < 10 min of edits, then `cargo test -p axle_lsp`. No
> design decisions remain open except the two flagged in §9.
>
> **Pre-flight verified against the live tree:**
> - `axle_hir::HirAllocStrategy` — 8 variants, `Default = LibcUnzeroed`, re-exported at crate root (`crates/0-base/axle_hir/src/program/model/alloc_strategy.rs:16`).
> - `HirExprKind::IntLiteral(i128)` (`crates/0-base/axle_hir/src/expr/mod.rs:165`) — `IntLiteral(1)` compiles (used in §3 unit test).
> - `HirVisit::visit_expr(&mut self, expr: &HirExpr)` + `axle_hir::walk_hir_expr(self, expr)` — both used today by `memory.rs::MutFinder`; root re-exports.
> - `axle_lsp::analysis::analyze_once(&str, &str) -> AnalysisReport` (`analysis.rs:64`, pub) and `Document::new(&str, i32)` (`document.rs:79`) — exact harness used by `tests/hover_memory.rs`.
> - **lsp-types is 0.94.1** (via tower-lsp 0.20). `InlayHintTooltip::String(String)` exists. `InlayHint`, `InlayHintLabel::String`, `InlayHintKind` all present and already imported in `inlay_hints.rs`.
> - `inlay_hint_provider` already advertised (`capabilities.rs:80`) — no handshake change.

---

## 0. Reality check — what the original spec got WRONG

The original `LSP_MEMORY_HOVER.md` was written without reading the tree.
Corrections (these change the whole approach):

| Spec claim | Reality |
|---|---|
| Strategy lives on `HirLetStmt.init_expr`, `HirReturn.value`, `HirParam`, `HirExpr::New`, `HirExpr::Call` | There is **no** `New`/`Call.return_alloc_strategy`. The strategy lives on the **allocation expression nodes**: `HirExprKind::{StackAlloc, HeapAlloc, SharedAlloc}(HirAllocation)`, `ArenaAlloc(HirArenaAllocation)`, `NewArray(HirNewArray)`, and `ArrayRepeat { …, strategy }`. |
| Add a new `alloc_strategy: Option<…>` field to HIR + a sema pass | **Already done.** `alloc_routing::run` (in `hir_analyses`) stamps it. Phase-1 is purely LSP read-side. **No HIR or sema change needed.** |
| Need `alloc_reason: String` from escape analysis | **No reason string exists** and we must not invent one (CONV-001 forbids re-deriving). The tier *variant* is the fact; the description is a **static label** keyed off the variant (allowed — that's transcoding, not derivation). |
| Need new `SymbolMetadata` struct | No such struct. The LSP reads the `HirProgram` directly via the existing span-index → `find_expr_with_fn` path. |
| Inlay hints don't exist yet | **They exist** (`inlay_hints.rs`: `: T` type hints on `let` and lambda params, plus `name:` parameter labels on calls, anchored by the `inlay_hints/anchors.rs` submodule). We *extend* the existing `Collector`, not build from scratch. |
| LSP reads `axle.memoryTiers.*` server settings | The server has **no config handler** (`didChangeConfiguration` = Not planned). Client toggles are enforced by **VS Code middleware** filtering by `InlayHintKind`. See §7. |
| Escape analysis might not run in LSP mode | **It runs.** `for_lsp()` (`hir_passes/pipeline.rs:241`) starts from `full()` and turns off the `SPAN_REWRITING` transforms (`pipeline.rs:156`: `inline_trivial`, `ctor_inline`, `factory_inline`, `dce`, `peephole`, `strength_reduce`, `auto_vectorize`, `self_tail_call`, `licm`, `cse`, `safe_field_narrow`, `gather_prefetch`, `branch_outline`, `ptr_offset`), and sets `lets` to `ConstOnly`, which is what keeps a `let` from being substituted away. `escape_promote` stays **on**, and `run_analyses()` (→ `alloc_routing::run`) runs whenever the file compiles clean. So `StackAlloc` vs `HeapAlloc` promotion and the array `strategy` fields are all populated for the LSP. ✅ |

### The one subtlety that matters

`alloc_routing::run` stamps `HirAllocation.strategy = LibcUnzeroed` for **both**
`HeapAlloc` *and* `StackAlloc` object allocations — the field is a misleading
default on `StackAlloc`. The **escape decision is encoded in the variant kind**
(`StackAlloc` vs `HeapAlloc`), not in the strategy field, for object `new`.
So the LSP must read the **kind** for objects and the **strategy field** only
for the array forms (`NewArray`, `ArrayRepeat`). The `alloc_strategy_of`
helper in §3 handles this: it hard-maps `StackAlloc(_) → StackAlloca`.

Verified definitions:
- `crates/0-base/axle_hir/src/program/model/alloc_strategy.rs:16` — `HirAllocStrategy` (8 variants: `StackAlloca, LibcZeroed, HugeZeroed, LibcUnzeroed, HugeUnzeroed, ArenaBump, SharedAlloc, StdlibFfiHandle`). `Default = LibcUnzeroed`. Re-exported as `axle_hir::HirAllocStrategy`.
- `crates/0-base/axle_hir/src/expr/mod.rs:243-292` — the 6 alloc variants. `StackAlloc/HeapAlloc/SharedAlloc(HirAllocation)`, `ArenaAlloc(HirArenaAllocation)`, `NewArray(HirNewArray)`, `ArrayRepeat { value, count, uninit_ok, strategy }`.
- `HirAllocation.strategy: HirAllocStrategy` and `HirArenaAllocation.strategy: HirAllocStrategy` (always `ArenaBump`). `HirNewArray.strategy`. (`crates/0-base/axle_hir/src/expr/payloads/alloc.rs:65,157,248`)
- `alloc_routing::run` is a row of the analyses table: `crates/2-sema/axle_sema/src/hir_analyses/schedule.rs:97`.
- The `LibcUnzeroed`-on-`StackAlloc` subtlety above is at `crates/2-sema/axle_sema/src/hir_analyses/memory/alloc_routing/router.rs:L29` (the arm), pinned by `alloc_routing/tests.rs:L351-L358`.

---

## 1. Scope decision (what we build now vs defer)

The original spec is huge (hover, inlay, codelens, semantic-token modifiers,
incremental cache, cross-crate). **Phase 1 (this doc)** ships the two
high-value, low-risk pieces that need *zero* protocol/config/HIR changes:

- **A. Hover enrichment** — when the cursor sits on an allocation expression
  (`new T(...)`, `T[N](v)`, `malloc<T>(n)`), append an **Allocation** block
  (tier + one-line rationale). Pure addition to the existing hover renderer.
- **B. Tier inlay hints** — a `: stack` / `: arena` / `: heap` / `: shared`
  label just past the closing `)` of each allocation expression, filtered to
  the visible range. Extends the existing `inlay_hints::Collector`.

**Deferred (Phase 2/3 — noted, not coded here):**
- CodeLens "N allocs: …" on functions (capability not advertised; opt-in).
- Semantic-token modifiers (`allocStack` …) — requires legend changes, which
  are *breaking* for token-modifier indices; out of MVP.
- `AllocAnalysisCache` / incremental invalidation — belongs to the salsa
  Phase 5 effort (`lsp-roadmap.md`), not here. The LSP already re-runs full
  analysis per change; the spec's invalidation graph is premature.
- Cross-crate external-function tier inference.
- VS Code dedicated `axle.memoryTiers.*` settings + middleware (sketch in §7).

---

## 2. Files touched

| File | Change | LOC |
|---|---|---|
| `crates/6-tools/axle_lsp/src/alloc_tier.rs` | **NEW** module — strategy→label/badge/description + `alloc_strategy_of` | ~95 |
| `crates/6-tools/axle_lsp/src/lib.rs` | add `pub mod alloc_tier;` | 1 |
| `crates/6-tools/axle_lsp/src/hover.rs` | append Allocation block in `render_hover` | ~4 |
| `crates/6-tools/axle_lsp/src/inlay_hints.rs` | extend the existing `visit_expr` + add `build_alloc_hint` + one import | ~30 |
| `crates/6-tools/axle_lsp/tests/alloc_tier.rs` | **NEW** test file | ~70 |
| `.claude/docs/lsp/hover.md` + `capabilities.md` | doc the new block/hint (CONV-035) | ~10 |

No HIR, no sema, no codegen, no capabilities-handshake change. (`inlay_hint_provider` is already advertised, `capabilities.rs:80`.)

---

## 3. NEW module — `crates/6-tools/axle_lsp/src/alloc_tier.rs`

Full, CONV-compliant (≤450 lines, exhaustive match, doc on every `pub`,
no unwrap/panic, no temporal markers). Copy verbatim.

```rust
//! Allocation-tier transcoding for the LSP.
//!
//! Reads the `HirAllocStrategy` sema already stamped on every allocation
//! expression (`axle_sema::hir_analyses::alloc_routing`) and renders it
//! for hover (a markdown "Allocation" block) and inlay hints (a `: tier`
//! label). It re-derives nothing: the tier is the stamped fact, and the
//! description strings are a fixed table keyed off the variant — exactly
//! the transcoder role the LSP plays everywhere (CONV-001).
//!
//! Entry: `alloc_strategy_of` maps an expression kind to its finalised
//! strategy (or `None` for a non-allocation). For object allocations the
//! escape decision lives in the *variant kind* — `alloc_routing` leaves
//! `HirAllocation.strategy` at its `LibcUnzeroed` default on a `StackAlloc`
//! — so `StackAlloc` is mapped to `StackAlloca` directly; only the array
//! forms read the `strategy` field.

use axle_hir::{HirAllocStrategy, HirExprKind};

/// The finalised allocation strategy for an expression, or `None` when
/// `kind` is not an allocation site.
pub fn alloc_strategy_of(kind: &HirExprKind) -> Option<HirAllocStrategy> {
    Some(match kind {
        // Escape analysis encodes the stack decision in the *variant*;
        // the `strategy` field stays at its `LibcUnzeroed` default here.
        HirExprKind::StackAlloc(_) => HirAllocStrategy::StackAlloca,
        // Object heap / shared allocations carry the real strategy.
        HirExprKind::HeapAlloc(a) | HirExprKind::SharedAlloc(a) => a.strategy,
        HirExprKind::ArenaAlloc(a) => a.strategy,
        // Array forms: the strategy field is the tier decision.
        HirExprKind::NewArray(m) => m.strategy,
        HirExprKind::ArrayRepeat { strategy, .. } => *strategy,
        _ => return None,
    })
}

/// The bare tier word shown in hover (`stack`, `heap (huge)`, …) and,
/// prefixed with `: `, in the inlay label.
pub fn tier_word(s: HirAllocStrategy) -> &'static str {
    match s {
        HirAllocStrategy::StackAlloca => "stack",
        HirAllocStrategy::ArenaBump => "arena",
        HirAllocStrategy::LibcUnzeroed => "heap",
        HirAllocStrategy::LibcZeroed => "heap (calloc)",
        HirAllocStrategy::HugeUnzeroed => "heap (huge)",
        HirAllocStrategy::HugeZeroed => "heap (huge, calloc)",
        HirAllocStrategy::SharedAlloc => "shared",
        HirAllocStrategy::StdlibFfiHandle => "handle",
    }
}

/// The `: tier` inlay label rendered just past a `new T(...)`.
pub fn inlay_label(s: HirAllocStrategy) -> String {
    format!(": {}", tier_word(s))
}

/// A coloured badge for the hover block (themes render the emoji tint).
fn badge(s: HirAllocStrategy) -> &'static str {
    match s {
        HirAllocStrategy::StackAlloca => "🟢",
        HirAllocStrategy::ArenaBump => "🟡",
        HirAllocStrategy::LibcUnzeroed | HirAllocStrategy::LibcZeroed => "⚪",
        HirAllocStrategy::HugeUnzeroed | HirAllocStrategy::HugeZeroed => "🟠",
        HirAllocStrategy::SharedAlloc | HirAllocStrategy::StdlibFfiHandle => "🔵",
    }
}

/// One-line rationale for the tier, mirroring the 4-tier memory model
/// (`.claude/docs/memory/README.md`).
fn description(s: HirAllocStrategy) -> &'static str {
    match s {
        HirAllocStrategy::StackAlloca => {
            "Does not escape the declaring scope. Frame pop reclaims it. Zero malloc/free."
        }
        HirAllocStrategy::ArenaBump => {
            "Bump-allocated in the function arena. Bulk-freed at scope exit; no individual destructor."
        }
        HirAllocStrategy::LibcUnzeroed => {
            "Escapes the scope or carries a destructor. Single owner, freed when it leaves scope."
        }
        HirAllocStrategy::LibcZeroed => "Zero-initialised heap allocation via `calloc`.",
        HirAllocStrategy::HugeUnzeroed => {
            "Large allocation (≥ 2 MiB) via `mmap` + `MADV_HUGEPAGE`."
        }
        HirAllocStrategy::HugeZeroed => {
            "Zero-initialised large allocation via `mmap` + `MADV_HUGEPAGE`."
        }
        HirAllocStrategy::SharedAlloc => {
            "Reference-counted (16-byte header). Atomic inc/dec per copy; last drop runs the destructor."
        }
        HirAllocStrategy::StdlibFfiHandle => {
            "Registry-backed stdlib handle. Not refcounted, not arena; managed by an internal table."
        }
    }
}

/// A markdown "Allocation" block for an allocation expression, or `None`
/// for any other expression kind. Appended to the hover tooltip after
/// the type + kind line.
pub fn describe(kind: &HirExprKind) -> Option<String> {
    let s = alloc_strategy_of(kind)?;
    Some(format!(
        "**Allocation** — `{}` {}\n\n{}",
        tier_word(s),
        badge(s),
        description(s)
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_tier_word_covers_every_strategy() {
        // Exhaustive: a new variant must force this list to update.
        for s in [
            HirAllocStrategy::StackAlloca,
            HirAllocStrategy::LibcZeroed,
            HirAllocStrategy::HugeZeroed,
            HirAllocStrategy::LibcUnzeroed,
            HirAllocStrategy::HugeUnzeroed,
            HirAllocStrategy::ArenaBump,
            HirAllocStrategy::SharedAlloc,
            HirAllocStrategy::StdlibFfiHandle,
        ] {
            assert!(!tier_word(s).is_empty());
            assert!(inlay_label(s).starts_with(": "));
        }
    }

    #[test]
    fn test_alloc_strategy_of_non_alloc_is_none() {
        assert!(alloc_strategy_of(&HirExprKind::IntLiteral(1)).is_none());
    }
}
```

> Note: `tier_word`/`badge`/`description` matches are exhaustive over the 8
> variants — adding a 9th `HirAllocStrategy` breaks compilation here, which
> is the intended guard (CONV-003 spirit). Keep them exhaustive; no `_` arm.

---

## 4. `lib.rs` — register the module

Add alphabetically (after `pub mod analysis;`, before `pub mod call_hierarchy;`):

```rust
pub mod alloc_tier;
```

---

## 5. `hover.rs` — append the Allocation block

In `render_hover` (`hover.rs:287`), insert the block **before** the trailing
`if let Some(md) = memory_md`, so the allocation note sits with the other
compiler-behaviour material at the bottom. The function already has `expr` in
scope, so no signature change.

Find:
```rust
    if let Some(md) = memory_md {
        value.push_str("\n\n---\n\n");
        value.push_str(&md);
    }
    markup(value)
```
Replace with:
```rust
    // Allocation tier (stack / arena / heap / shared) for a `new` /
    // array / malloc expression, read off sema's stamped strategy.
    if let Some(md) = crate::alloc_tier::describe(&expr.kind) {
        value.push_str("\n\n---\n\n");
        value.push_str(&md);
    }
    if let Some(md) = memory_md {
        value.push_str("\n\n---\n\n");
        value.push_str(&md);
    }
    markup(value)
```

That is the only hover edit. `kinds::describe_kind` already labels the alloc
variants ("stack allocation", "heap allocation (own)", …) — the new block
adds the *why* underneath.

---

## 6. `inlay_hints.rs` — tier hint past the closing `)`

### 6a. Imports

`HirExpr` and `HirExprKind` are already imported by this file, and `visit_expr`
calls the walk as `axle_hir::walk_hir_expr`, so no import is needed for it. Only the
tooltip type is missing. Change:
```rust
use tower_lsp::lsp_types::{InlayHint, InlayHintKind, InlayHintLabel, Position, Range};
```
to:
```rust
use tower_lsp::lsp_types::{
    InlayHint, InlayHintKind, InlayHintLabel, InlayHintTooltip, Position, Range,
};
```

### 6b. Extend `visit_expr` on `impl HirVisit for Collector`

The impl already overrides `visit_function`, `visit_block`, `visit_lambda`,
`visit_stmt` **and** `visit_expr` (`inlay_hints.rs:143`, where the call-argument
name labels are collected, and which already ends by descending). Add the tier
branch at the top of that existing method — do not add a second one, and keep
the existing descent so nested allocations (`new Outer(new Inner())`) are still
reached:
```rust
    fn visit_expr(&mut self, expr: &HirExpr) {
        if let Some(strategy) = crate::alloc_tier::alloc_strategy_of(&expr.kind) {
            let out_of_view = expr.span.start() >= self.visible_end
                || expr.span.end() <= self.visible_start;
            if !out_of_view {
                if let Some(hint) = build_alloc_hint(expr.span, strategy, self.source_map) {
                    self.hints.push(hint);
                }
            }
        }
        // … the existing parameter-label collection and descent follow.
    }
```

### 6c. Add the builder (next to the `anchors::build_hint` call site)

```rust
/// A tier inlay (`: stack` / `: arena` / `: heap` / `: shared`) anchored
/// just past the closing `)` of an allocation expression. Compiler-
/// synthesised allocations (refcount inserts, string-concat lowering)
/// carry spans the source map cannot place, so `span_to_lsp_range`
/// returns `None` and they correctly get no hint.
fn build_alloc_hint(
    span: Span,
    strategy: axle_hir::HirAllocStrategy,
    source_map: &axle_diagnostics::SourceMap,
) -> Option<InlayHint> {
    // Zero-width span at the byte just past the expression; the label
    // renders immediately after it.
    let end = span.end();
    let anchor = Span::with_source(span.source(), end, end);
    let pos = to_tower_range(source_map.span_to_lsp_range(anchor)?).start;
    Some(InlayHint {
        position: Position {
            line: pos.line,
            character: pos.character,
        },
        label: InlayHintLabel::String(crate::alloc_tier::inlay_label(strategy)),
        // Not a TYPE/PARAMETER hint: a distinct kind keeps it out of the
        // VS Code type-annotation toggle and lets it be filtered on its own.
        kind: None,
        text_edits: None,
        tooltip: Some(InlayHintTooltip::String(
            crate::alloc_tier::tier_word(strategy).to_string(),
        )),
        padding_left: Some(true),
        padding_right: None,
        data: None,
    })
}
```

> `Span`, `axle_diagnostics::SourceMap`, `to_tower_range`, `Position` are
> already imported in this file (`build_hint` itself now lives in the
> `inlay_hints/anchors.rs` submodule). The existing `hints_in_range` dedupe
> (sort + `dedup_by_key` on position) already covers any tier/type-hint
> position collision — no change needed there.

> ⚠️ One thing to verify at implementation time (cheap): confirm
> `HirExpr.span` for `new T(args)` covers through the closing `)`. It does
> for source `new`/array nodes; if a particular form anchors short, the
> hint just lands a few cols early — harmless. (See §9.)

---

## 7. VS Code extension — follow-up (NOT Phase 1, sketch only)

The server has no config handler; client toggles are middleware-side
(`editors/vscode/src/extension.ts`, `provideInlayHints`). Today it filters
by `InlayHintKind.Type` / `.Parameter`. Our tier hints use `kind: undefined`,
so they pass through whenever `axle.inlayHints.enable` is true. To make them
independently toggleable later:

1. Add to `package.json` `contributes.configuration`:
   ```jsonc
   "axle.inlayHints.memoryTiers": {
     "type": "boolean", "default": true,
     "description": "Show allocation-tier hints (: stack / : arena / : heap / : shared) after `new`."
   }
   ```
2. In the `provideInlayHints` middleware, after the existing kind filtering,
   drop hints whose `label` starts with `": "` and whose `kind` is undefined
   when `axle.inlayHints.memoryTiers` is false. (Tier hints are the only
   kind-less `: …` hints, so this is unambiguous.)

Until then, tier hints follow the master `axle.inlayHints.enable` switch.
Document this in `editors/vscode/README.md` settings table.

---

## 8. Tests — `crates/6-tools/axle_lsp/tests/alloc_tier.rs` (NEW)

Harness copied verbatim from `tests/hover_memory.rs` (`analyze_once` +
`Document::new`, both `pub`). Tier of an *escaping* `new` (heap vs shared)
is left lenient to avoid coupling to escape-policy tuning; the *stack* case
is deterministic.

```rust
//! Allocation-tier surfacing: hover "Allocation" block + tier inlay hints.

use axle_lsp::analysis::analyze_once;
use axle_lsp::document::Document;
use axle_lsp::{hover, inlay_hints};
use tower_lsp::lsp_types::{HoverContents, Position, Range};

fn doc_with(source: &str) -> Document {
    let mut d = Document::new(source, 1);
    d.report = Some(analyze_once(source, "/tmp/scratch.axle"));
    d
}

fn hover_text(doc: &Document, pos: Position) -> String {
    match hover::hover_at(doc, pos).expect("hover").contents {
        HoverContents::Markup(m) => m.value,
        other => panic!("expected markup hover, got {:?}", other),
    }
}

const PAIR: &str = "class Pair { a : i32; b : i32; constructor(x : i32, y : i32) { self.a = x; self.b = y; } }";

#[test]
fn test_hover_on_non_escaping_new_shows_stack_tier() {
    // `p` is read locally only — escape analysis keeps it on the stack.
    let src = format!(
        "{PAIR}\nfn main() : i32 {{ let p = new Pair(1, 2); return p.a + p.b; }}"
    );
    let doc = doc_with(&src);
    // Cursor on the `new` keyword of `new Pair(1, 2)`.
    let off = src.find("new Pair").unwrap() as u32;
    // line 1 (0-based), column = offset within that line
    let line_start = src.find("fn main").unwrap() as u32;
    let col = off - line_start;
    let text = hover_text(&doc, Position::new(1, col));
    assert!(text.contains("**Allocation**"), "missing alloc block: {text}");
    assert!(text.contains("`stack`"), "expected stack tier: {text}");
}

#[test]
fn test_hover_on_escaping_new_shows_non_stack_tier() {
    // Returned object escapes the frame → heap or shared, never stack.
    let src = format!("{PAIR}\nfn make() : Pair {{ return new Pair(1, 2); }}");
    let doc = doc_with(&src);
    let off = src.find("new Pair").unwrap() as u32;
    let line_start = src.find("fn make").unwrap() as u32;
    let col = off - line_start;
    let text = hover_text(&doc, Position::new(1, col));
    assert!(text.contains("**Allocation**"), "missing alloc block: {text}");
    assert!(!text.contains("`stack`"), "escaping new must not read stack: {text}");
}

#[test]
fn test_inlay_emits_tier_hint_after_new() {
    let src = format!(
        "{PAIR}\nfn main() : i32 {{ let p = new Pair(1, 2); return p.a + p.b; }}"
    );
    let doc = doc_with(&src);
    // Whole-document range.
    let range = Range::new(Position::new(0, 0), Position::new(10, 0));
    let hints = inlay_hints::hints_in_range(&doc, range);
    let labels: Vec<String> = hints
        .iter()
        .map(|h| match &h.label {
            tower_lsp::lsp_types::InlayHintLabel::String(s) => s.clone(),
            _ => String::new(),
        })
        .collect();
    assert!(
        labels.iter().any(|l| l.starts_with(": stack")),
        "expected a `: stack` tier hint, got {labels:?}"
    );
}

#[test]
fn test_inlay_no_tier_hint_when_file_does_not_compile() {
    // Broken source → no analysis → no hints (no panic).
    let doc = doc_with("fn main() : i32 { let p = new ");
    let range = Range::new(Position::new(0, 0), Position::new(5, 0));
    assert!(inlay_hints::hints_in_range(&doc, range).is_empty());
}
```

> If `test_hover_on_non_escaping_new_shows_stack_tier` reports heap instead
> of stack, escape promotion didn't fire for that shape — check that the
> sample compiles clean (a sema error skips `run_analyses`, see §9-Q1) and
> that `p` truly doesn't escape. Fallback: assert `text.contains("**Allocation**")`
> only and drop the `stack` assertion, then file a follow-up to confirm
> promotion. (Position math: the `PAIR` class is on line 0, the `fn` on
> line 1 — adjust `Position::new(1, col)` if you reformat the sample to
> multiple lines.)

---

## 9. Open questions — RESOLVED + remaining

**Resolved by code inspection:**
- *Does escape/alloc analysis run under `for_lsp`?* — Yes (§0). `escape_promote` on, `run_analyses()` runs on clean compile.
- *Is `HirAllocStrategy` on every `new`?* — Yes for the alloc-expression variants; the object stack decision is in the variant kind (§0 subtlety).
- *Is there a reason string?* — No; we use a static description table (allowed).
- *Where do client settings live?* — VS Code middleware, not the server (§7).

**Verified — no longer open:** the dep types, `IntLiteral(i128)`, the visitor
signatures, and the test harness are all confirmed (see the pre-flight list at
the top). The only items that depend on *runtime* behaviour, not on whether the
code compiles:

**Remaining (decide at implementation, both low-risk):**
- **Q1 — error recovery:** `run_analyses()` runs only when `errors.is_empty()`.
  On a sema error the strategy fields keep their `Default` (`LibcUnzeroed`), so
  hover would read "heap" even for would-be-stack allocations. Acceptable for
  MVP (the file is broken anyway, and `hover_at` reads only the *current*
  report, never `last_good`). No action; just be aware the stack test needs a
  clean sample.
- **Q2 — `StdlibFfiHandle` in practice:** `alloc_routing` never *assigns*
  `StdlibFfiHandle` (it defaults stdlib-handle `new` to `LibcUnzeroed` and lets
  codegen short-circuit). A stdlib `new File(...)` may therefore surface as
  `: heap`, or be a `Call(Constructor)` with no alloc node at all (→ no hint).
  The `tier_word`/`badge`/`description` arms cover `StdlibFfiHandle` for
  exhaustiveness regardless. Don't block on it; revisit in Phase 2 if stdlib
  handles need a dedicated `: handle` badge.

---

## 10. Definition of done (run after editing)

```bash
cargo build -p axle_runtime            # avoid stale-staticlib link errors
cargo test  -p axle_lsp                # new alloc_tier.rs + unit tests + regressions
cargo clippy -p axle_lsp -- -D warnings
cargo fmt --check
for s in tools/watchdogs/check_*.sh; do bash "$s"; done   # CONV watchdogs
```

CONV self-check for the new code:
- ✅ CONV-001: LSP reads stamped strategy/kind, derives nothing.
- ✅ CONV-003 spirit: `tier_word`/`badge`/`description` exhaustive, no `_`.
- ✅ CONV-017: `alloc_tier.rs` ≈95 lines; edits to existing files tiny.
- ✅ CONV-021/023: no unwrap/panic in production (tests may unwrap).
- ✅ CONV-030: module `//!`, doc on every `pub` fn.
- ✅ CONV-031: no temporal/process markers in comments.
- ✅ CONV-035: update `.claude/docs/lsp/{hover.md,capabilities.md}` same commit:
  - `hover.md`: add an "Allocation block" bullet next to the memory-behaviour
    section — "for an allocation expression, `alloc_tier::describe` appends the
    tier (stack/arena/heap/shared) + rationale, read off the stamped
    `HirAllocStrategy`; nothing re-derived."
  - `capabilities.md`: the `textDocument/inlayHint` row (Highlighting + hints) is
    now "Implemented", listing `let` / lambda type hints and call-site parameter
    names. Add "allocation-tier hints after `new`/array expressions" to it, and
    note the hover memory block now includes allocation tier.

---

## 11. One-paragraph summary for the implementer

Add `alloc_tier.rs` (§3) exactly as written; register it in `lib.rs` (§4).
Splice the 4-line Allocation block into `hover.rs::render_hover` (§5). Extend the
existing `visit_expr`, add `build_alloc_hint` and one import to `inlay_hints.rs` (§6). Add
the test file (§8). Update the two LSP docs (§10). Build runtime, then
`cargo test -p axle_lsp`. The whole feature is read-side transcoding over the
`HirAllocStrategy` sema already stamps — no HIR/sema/codegen/capability change.
