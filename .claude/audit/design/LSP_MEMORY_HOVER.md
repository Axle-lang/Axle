# LSP Memory Tier Hover & Inlay Hints — Implementation Spec

> **⚠️ Hover PART LANDÉE — §2 modèle de données INEXACT.**
> Le **hover** affiche déjà tier + ownership + mutation + slot :
> `crates/6-tools/axle_lsp/src/memory.rs` (`describe()` / `storage_label()` /
> `ownership_label()`), câblé dans `hover.rs` (`hover.rs:74`, `:126`, `:132`). Mais il lit
> le **4-tier `axle_hir::ty::Tier`** (Stack/Arena/Heap/Shared) via `HirType::type_tier()`
> sur le type **déclaré** — donc l'ownership que la source a écrite, pas la décision
> d'allocation : `memory.rs::storage_label` le dit lui-même, « les passes d'escape
> réécrivent le nœud d'allocation et laissent l'annotation en place ».
>
> L'enum `HirAllocStrategy` que la §2.2 liste **existe**, avec exactement ces huit
> variantes et `Default = LibcMalloc`
> (`crates/0-base/axle_hir/src/program/alloc_strategy.rs:16`) ; il est stampé par
> `axle_sema::hir_analyses::alloc_routing` — pas par un `analysis::escape_and_promotion`,
> qui n'existe pas. Ce qui reste faux dans la §2 : les chemins de champ qu'elle invente
> (`HirLetStmt.init_expr.alloc_strategy`, `HirExpr::Call.return_alloc_strategy`) — la
> strategy vit sur les nœuds d'allocation eux-mêmes (`HirAllocation.strategy`,
> `HirArenaAllocation.strategy`, `HirMallocArray.strategy`,
> `ArrayRepeat { …, strategy }`, `crates/0-base/axle_hir/src/expr/payloads.rs`) — et la
> struct `SymbolMetadata`, absente du LSP.
> **Le plan corrigé et applicable est [`LSP_MEMORY_HOVER_prepared.md`](LSP_MEMORY_HOVER_prepared.md).**
>
> **Restent ouverts** (forward work valide) : inlay hints de tier (§3.2 — les inlay hints
> émettent aujourd'hui le type et les noms de paramètres, jamais le tier), CodeLens
> d'empreinte d'alloc (§3.3 — `code_lens.rs` n'expose que « N references » /
> « N implementors »), modificateurs de semantic-tokens par tier (§3.4),
> `AllocAnalysisCache` incrémental (§4), et les réglages `axle.memoryTiers.*` (§5 — le
> serveur n'a aucun handler de configuration). À loger dans `lsp-roadmap.md`.
>
> ---
>
> **Status:** Draft v0.1 — hover shipped, inlay/codelens/incremental pending  
> **Target:** Axle Language LSP (`axle-lsp` / `crates/6-tools/axle_lsp/`)  
> **Scope:** Expose memory-tier decisions in IDE via LSP hover + inlay hints  
> **Author:** Generated for Claude Code implementation  

---

## 1. Goal

Surface the compiler's memory-tier decisions (stack, arena, heap, shared) to the user in real-time via:
- **Hover** on bindings (`let x = ...`, parameters, returns)
- **Inlay hints** on `new` expressions and function signatures
- **CodeLens** on function bodies summarizing allocation footprint

The user must see *where* their allocations live without writing annotations.

---

## 2. Data Source

### 2.1 Origin

`HirAllocStrategy` is stamped by `axle_sema::hir_analyses::alloc_routing`. It lives on:

| HIR Node | Field Path |
|----------|-----------|
| `HirLetStmt` | `.init_expr.alloc_strategy` (if init is `new`) |
| `HirReturn` | `.value.alloc_strategy` (if value is `new`) |
| `HirParam` | **Not directly** — inferred from the function's escape set + binding type |
| `HirExpr::New` | `.alloc_strategy` directly |
| `HirExpr::Call` | `.return_alloc_strategy` (for calls returning `new`-created values) |

### 2.2 Strategy Variants

```rust
// crates/0-base/axle_hir/src/program/alloc_strategy.rs — verbatim variant set
enum HirAllocStrategy {
    StackAlloca,       // alloca in entry block — zero malloc/free
    LibcCalloc,        // calloc — zero-initialized heap
    HugeCalloc,        // mmap + MADV_HUGEPAGE + zero-fill
    LibcMalloc,        // libc malloc — non-zero heap
    HugeAlloc,         // mmap + MADV_HUGEPAGE, no zero-fill
    ArenaBump,         // inline bump pointer — bulk-free at scope exit
    SharedAlloc,       // axle_shared_alloc — 16-byte refcount header
    StdlibFfiHandle,   // registry-backed handle (Mutex, etc.)
}
```

### 2.3 What the LSP needs

A new field in the symbol table / HIR metadata cache:

```rust
// crates/6-tools/axle_lsp/src/symbols.rs (or equivalent)
pub struct SymbolMetadata {
    // ... existing fields (type, span, kind, etc.)

    /// Memory tier resolved by sema. None if not an allocation site.
    pub alloc_strategy: Option<HirAllocStrategy>,

    /// Human-readable reason for the tier decision (for hover details).
    /// Populated by the escape-analysis pass.
    pub alloc_reason: Option<String>,

    /// Whether this binding is known to escape its declaring scope.
    /// Derived from escape-analysis results.
    pub escapes_scope: Option<bool>,
}
```

**Key rule:** The LSP **must not re-run escape analysis**. It reads the already-computed `HirAllocStrategy` from the sema result. If sema fails (parse error, type error), the field is `None` and the LSP shows nothing (or "last known" if cached).

---

## 3. LSP Protocol Extensions

### 3.1 Hover (`textDocument/hover`)

**Trigger:** Mouse hover on any binding or `new` expression.

**Response format:**

```json
{
  "contents": {
    "kind": "markdown",
    "value": "**Point** — `class`\n\n**Memory tier:** `StackAlloca` \u2705\n**Why:** Does not escape declaring scope. Zero `malloc`, zero `free`.\n\n**Ownership:** `borrowed` (default)"
  }
}
```

**Markdown template per tier:**

| Tier | Badge | Hover Text |
|------|-------|-----------|
| `StackAlloca` | 🟢 `stack` | Does not escape declaring scope. Frame pop reclaims. Zero malloc/free. |
| `ArenaBump` | 🟡 `arena` | Bounded by function/loop scope. Bulk-free via `axle_arena_reset`. No individual destructor. |
| `LibcMalloc` | ⚪ `heap` | Escapes scope or has user-declared destructor. Single owner, freed on drop. |
| `LibcCalloc` | ⚪ `heap (calloc)` | Zero-initialized heap allocation. |
| `HugeAlloc` | 🟠 `heap (huge)` | ≥2 MiB allocation via `mmap` + `MADV_HUGEPAGE`. |
| `HugeCalloc` | 🟠 `heap (huge, calloc)` | Zero-initialized huge-page allocation. |
| `SharedAlloc` | 🔵 `shared` | Refcounted handle. Atomic inc/dec per copy. Thread-safe. |
| `StdlibFfiHandle` | 🔵 `handle` | Registry-backed stdlib handle (not refcounted, not arena). |

**For parameters:**

```markdown
**p : Point** — parameter (borrowed)

**Memory implication:** Callee cannot retain `p`. If caller passes `new Point(...)`,
compiler may promote to `StackAlloca`.
```

**For `own` parameters:**

```markdown
**p : own Point** — parameter (consumed)

**Memory implication:** Ownership transferred. Callee drops or reassigns.
No escape analysis needed for caller's allocation.
```

**For `mut` parameters:**

```markdown
**p : mut Point** — parameter (mutable borrow)

**Memory implication:** In-place mutation, no ownership transfer.
Allocation tier unchanged.
```

### 3.2 Inlay Hints (`textDocument/inlayHint`)

**Trigger:** Automatic, configurable via LSP setting `axle.memoryTiers.inlayHints.enabled` (default: `true`).

**Where shown:**

| Location | Hint Text | Position |
|----------|-----------|----------|
| After `new T(...)` | `: stack`, `: arena`, `: heap`, `: shared` | After the closing `)` |
| After `new shared T(...)` | `: shared` | After the closing `)` |
| After function name in declaration | `→ stack` / `→ heap` etc. | After return type (if return is `new`-created) |
| Before loop header | `// arena per-iteration` | As leading comment hint (if loop body allocations are arena-scoped) |

**Example:**

```axle
let a = new Point(0, 0);     // inlay: `: stack`
let b = new Buffer(4096);    // inlay: `: arena`
let c = new Cache();         // inlay: `: heap`
let d = new shared Cache();  // inlay: `: shared`
```

**Inlay hint payload (LSP):**

```json
{
  "position": { "line": 3, "character": 24 },
  "label": ": stack",
  "kind": 1,
  "tooltip": {
    "kind": "markdown",
    "value": "**StackAlloca** — Zero malloc/free. Frame pop reclaims."
  },
  "paddingLeft": true,
  "paddingRight": false
}
```

**Color coding (via `textDocument/inlayHint` + client-side theming):**
- `stack` → green tint
- `arena` → yellow tint  
- `heap` / `heap (calloc)` / `heap (huge)` → neutral/gray
- `shared` / `handle` → blue tint

### 3.3 CodeLens (`textDocument/codeLens`)

**Trigger:** On function declarations. Configurable: `axle.memoryTiers.codeLens.enabled` (default: `false` — opt-in to avoid noise).

**Display:**

```
fn process(items : List<Point>) : i32  [3 allocs: 2 stack, 1 arena]
```

**Command on click:** `axle.showAllocDetails` — opens a panel/buffer with a table:

| Line | Allocation | Tier | Reason |
|------|-----------|------|--------|
| 4 | `new Point(0,0)` | StackAlloca | Non-escaping local |
| 6 | `new Buffer(1024)` | ArenaBump | Loop-scoped, non-escaping per-iteration |

### 3.4 Semantic Tokens (optional enhancement)

If the LSP already implements semantic highlighting, add a custom token modifier:

```
modifier: allocStack | allocArena | allocHeap | allocShared
```

This lets themes color `new` expressions by tier directly in the editor buffer.

---

## 4. Incremental Invalidation Strategy

### 4.1 Problem

Escape analysis is **function-local but caller-sensitive**. Changing `fn foo()` can affect the escape sets of its callers, which affects their alloc strategies.

### 4.2 Solution: Tiered Invalidation

```rust
// crates/6-tools/axle_lsp/src/incremental.rs
pub struct AllocAnalysisCache {
    /// HIR → alloc strategy, per function
    per_function: HashMap<FunctionId, FunctionAllocSummary>,

    /// Reverse dependency graph: which functions call which
    call_graph: HashMap<FunctionId, HashSet<FunctionId>>, // callee -> callers

    /// Version counter for cache entries
    generation: u64,
}

pub struct FunctionAllocSummary {
    pub strategies: HashMap<HirNodeId, HirAllocStrategy>,
    pub escape_set: EscapeSet,
    pub generation: u64,
}
```

**Invalidation rules:**

| Change Type | Invalidation Scope |
|-------------|-------------------|
| Edit inside function body (no signature change) | Re-run sema for this function only. If escape set unchanged → done. If changed → invalidate all callers recursively. |
| Change parameter ownership (`borrowed` → `own`) | Invalidate function + all callers (their alloc strategies may change). |
| Change return type | Invalidate function + all callers (callers' `let x = foo()` may change tier). |
| Add/remove `return` statement | Invalidate function + all callers (escape set changes). |
| Change field type in class | Invalidate all functions that `new` this class or access its fields. |

**Fixed-point / cutoff:**
- Propagate until no change or max 10 hops (prevent infinite churn on circular calls).
- If cutoff hit, mark affected files as "stale" and show cached values with a `~` prefix in the UI.

### 4.3 LSP Sync Strategy

Use **incremental document sync** (`TextDocumentSyncKind.Incremental`). On change:

1. Parse changed function(s) using existing tree-sitter/rowan incremental parser.
2. Run sema only on affected functions.
3. Compare new escape set to cached escape set.
4. If equal → no further work.
5. If different → update cache, queue caller invalidation, publish diagnostics + inlay refresh.

**Performance target:** <50ms for a 1000-line file edit on a mid-range laptop.

---

## 5. Configuration (LSP Settings)

```json
{
  "axle.memoryTiers": {
    "enabled": true,
    "hover": {
      "enabled": true,
      "showReason": true,
      "showOwnershipContract": true
    },
    "inlayHints": {
      "enabled": true,
      "showFor": ["newExpressions", "returns", "loops"],
      "compact": false
    },
    "codeLens": {
      "enabled": false,
      "showBreakdown": true
    },
    "colors": {
      "stack": "#4CAF50",
      "arena": "#FFC107",
      "heap": "#9E9E9E",
      "shared": "#2196F3"
    }
  }
}
```

---

## 6. Edge Cases & Honesty

### 6.1 Conservative escape analysis

When sema is uncertain, it defaults to heap. The LSP must **not** suggest that the user "should" get stack — the analysis is conservative by design.

**Display:**
- Heap allocations get neutral badge (not red/warning).
- No diagnostic warning for heap allocations (would be false-positive noise).

### 6.2 Broken / incomplete code

If sema fails (parse error, unresolved symbol), `alloc_strategy` is `None`.

**Display:**
- Inlay hints disappear (or show last cached value with `~` prefix if <5s old).
- Hover falls back to type-only (no tier info).

### 6.3 Cross-file / cross-crate calls

If `fn foo()` is in crate A and called from crate B, crate B's LSP instance may not have crate A's HIR.

**Display:**
- For external functions: show `heap (unknown — external function)` or omit tier info.
- Future: LSP workspace mode with cross-crate HIR sharing.

### 6.4 `unsafe { }` blocks

`unsafe` is sema-enforced (E0707 confines the unchecked surface; the watchdog
`check_no_raw_ptr_outside_unsafe.sh` is its early-warning mirror on the stdlib `.axle`
surface). The LSP shows tiers inside `unsafe` blocks like anywhere else — the allocations
exist and carry the same stamped strategy.

---

## 7. Implementation Checklist

### Phase 1 — Core plumbing (MVP)
- [ ] Read the strategy off the allocation nodes (`HirAllocation`, `HirArenaAllocation`, `HirMallocArray`, `ArrayRepeat`) — `alloc_routing` already stamps them, so no HIR or sema change is needed
- [ ] Expose `HirAllocStrategy` through the LSP's read path (`goto::find_expr_with_fn`)
- [ ] Implement hover provider: read `alloc_strategy`, format markdown
- [ ] Implement inlay hint provider for `new` expressions only
- [ ] Add LSP settings schema for `axle.memoryTiers.*`

### Phase 2 — Richness
- [ ] Add `alloc_reason: String` to HIR metadata (populate from escape-analysis diagnostics)
- [ ] Inlay hints for function return types
- [ ] Inlay hints for loop arena-scoping
- [ ] CodeLens on function declarations
- [ ] Semantic token modifiers for tier-based coloring
- [ ] Incremental invalidation cache (`AllocAnalysisCache`)

### Phase 3 — Polish
- [ ] Cross-crate HIR sharing for external function tier inference
- [ ] "Why this tier?" command (jump to escape-analysis reasoning)
- [ ] Performance: <50ms invalidation target
- [ ] Telemetry: opt-in metrics on which tiers users see most

---

## 8. Questions tranchées contre l'arbre

1. **HIR stability** — la strategy est sur les nœuds d'allocation, pas sur le `let` : pour un objet, la décision d'escape est dans la *variante* (`StackAlloc` vs `HeapAlloc`), `alloc_routing` laissant `HirAllocation.strategy` à son défaut `LibcMalloc` dans les deux cas (`hir_analyses/alloc_routing/mod.rs:97`). `malloc<T>(n)` porte la sienne dans `HirMallocArray.strategy`.
2. **Error recovery** — `run_analyses()` ne tourne que si la compilation est propre ; sur erreur les champs gardent leur `Default`. Le LSP lit donc « heap » sur un fichier cassé, pas une valeur partielle.
3. **Cross-compilation** — sans objet : le LSP ne touche jamais `SimdCapabilities`, et le manifeste projet est `axle.toml` (`axle_project/src/manifest.rs:39`), pas `.axle/config.toml`.
4. **Arena scoping for loops** — stampé sur le nœud de boucle : `arena_per_iteration` et `arena_finalizers_per_iteration` (`crates/0-base/axle_hir/src/stmt/payloads.rs:139`).
5. **Null safety** — `T | null` n'est pas un wrapper uniforme : une charge utile pointeur dépense le pointeur nul comme sentinelle, une charge utile inline devient la paire taguée `{ i1 present, T value }` (`crates/0-base/axle_hir/src/ty/nullable.rs`). Sans effet sur la strategy d'allocation.

---

## 9. Example: Full IDE Experience

**Source:**

```axle
fn process(path : string) : string ! IOException {
    let f = File.open(path);           // inlay: `: heap (handle)`
    defer f.close();

    let buf = new Buffer(4096);        // inlay: `: arena`
    let tmp = new Point(0, 0);         // inlay: `: stack`

    for (line of f.lines()) {         // inlay hint on loop: `// arena per-iteration`
        let chunk = new StringBuilder(); // inlay: `: arena`
        chunk.append(line);
        buf.write(chunk.toString());
    }

    return buf.toString();             // tmp: stack → frame pop. buf: arena → function exit reset.
}
```

**Hover on `buf`:**

```
Buffer (ArenaBump)
─────────────────
Bulk-freed at function exit via axle_arena_reset.
No individual destructor runs.
If Buffer had a user-declared destructor, this would 
be Heap (compiler routes dtor-bearing classes away from arena).
```

**Hover on `tmp`:**

```
Point (StackAlloca) ✅
─────────────────────
Zero malloc, zero free.
Frame pop reclaims storage.
Does not escape declaring scope.
```

---

## 10. Appendix: HirAllocStrategy → LSP String Mapping

```rust
impl HirAllocStrategy {
    pub fn to_lsp_label(&self, compact: bool) -> String {
        match self {
            Self::StackAlloca => if compact { ": st" } else { ": stack" }.into(),
            Self::ArenaBump => if compact { ": ar" } else { ": arena" }.into(),
            Self::LibcMalloc => if compact { ": hp" } else { ": heap" }.into(),
            Self::LibcCalloc => if compact { ": hc" } else { ": heap (calloc)" }.into(),
            Self::HugeAlloc => if compact { ": hu" } else { ": heap (huge)" }.into(),
            Self::HugeCalloc => if compact { ": huc" } else { ": heap (huge, calloc)" }.into(),
            Self::SharedAlloc => if compact { ": sh" } else { ": shared" }.into(),
            Self::StdlibFfiHandle => if compact { ": hdl" } else { ": handle" }.into(),
        }
    }

    pub fn to_lsp_badge(&self) -> &'static str {
        match self {
            Self::StackAlloca => "🟢",
            Self::ArenaBump => "🟡",
            Self::LibcMalloc | Self::LibcCalloc => "⚪",
            Self::HugeAlloc | Self::HugeCalloc => "🟠",
            Self::SharedAlloc | Self::StdlibFfiHandle => "🔵",
        }
    }

    pub fn to_lsp_description(&self) -> &'static str {
        match self {
            Self::StackAlloca => "Does not escape declaring scope. Frame pop reclaims. Zero malloc/free.",
            Self::ArenaBump => "Bounded by function/loop scope. Bulk-free via axle_arena_reset. No individual destructor.",
            Self::LibcMalloc => "Escapes scope or has user-declared destructor. Single owner, freed on drop.",
            Self::LibcCalloc => "Zero-initialized heap allocation via calloc.",
            Self::HugeAlloc => "Large allocation (≥2 MiB) via mmap + MADV_HUGEPAGE.",
            Self::HugeCalloc => "Zero-initialized large allocation via mmap + MADV_HUGEPAGE.",
            Self::SharedAlloc => "Refcounted handle. Atomic inc/dec per copy. Thread-safe. Last drop runs destructor.",
            Self::StdlibFfiHandle => "Registry-backed stdlib handle. Not refcounted, not arena. Managed by internal table.",
        }
    }
}
```

---

*End of spec.*
