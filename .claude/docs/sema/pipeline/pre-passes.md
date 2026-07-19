# Pre-passes — preregister + lower_declarations

Five sequential walkers over the AST, before any body is fully lowered. Avoids declaration-order constraints — a fn may call another defined below, a trait impl may precede the trait.

## The 5 passes

| Pass | Role |
|---|---|
| `preregister_ids` | Allocate `TypeId` for each struct/class/trait/enum/alias and `FunctionId` for each fn (incl. mangled class, **struct, and enum** body methods — each reserved slot is recorded per declaration position in `class_method_decl_fids`). Bodies untouched. |
| `preregister_signatures` | Resolve parameter / return types so call-site type checks have signatures available before bodies are walked. A `static fn` records **no** implicit `self` (mirrors `convert_method`); the `self` it does record for instance methods is the canonical `HeapOwned<User(class)>` pointer form `HirParameter::self_param` emits. |
| `preregister_field_layouts` | Compute the flattened, base-first field layout for each user class (`class B : A` stores `[A's fields…, B's own…]`); `field.index` is the real layout offset every later pass and codegen GEP reads. |
| `check_inheritance` | Validate the inheritance graph once every class id is registered — order-independent. Rejects a user `class` extending `Exception` transitively (E0001) and any inheritance cycle (E0032). The guard lives here, not in per-class body lowering, because a forward-referenced base is still a placeholder during `lower_declarations`. |
| `lower_declarations` | Walks bodies. Builds `HirFunction` / `HirTypeDef` payloads in the reserved slots. |

`use` classification (`classify_use_bindings` in `passes/mod.rs`) resolves
short stdlib spellings through `stdlib_metadata::canonical_module_path`
(the `MODULE_PATH_ALIASES` table — `std::math` → `std/numeric/math`)
before matching written paths against on-disk stdlib modules.

## `freeze()` after `lower_declarations`

```rust
ctx.naming.ids.freeze()
```

Locks the name → id tables and publishes `next_node_id` on the program so later passes can mint fresh `HirNodeId`s without colliding. Every typed setter on `IdTable` asserts `assert_unfrozen` so transforms can't accidentally mint a new id codegen wouldn't recognise.

After the freeze — and before any check runs — `synth_dtor::run` appends a synthesised field-freeing destructor for every class that owns heap fields and declares no `drop()` (see [`../../memory/runtime/destructors.md`](../../memory/runtime/destructors.md)). Running post-freeze gives the synthesised functions fresh `FunctionId`s with no index shift; running pre-check lets escape / drop passes read the destructor registry. It also publishes `HirProgram::synth_dtor_classes` (exactly the classes it synthesises a dtor for) so the arena owned-graph promotion (`ctor_inline` + `escape/arena`) can tell a synth-only-dtor container from a user-dtor one.

## Source

- `crates/2-sema/axle_sema/src/hir_builder/passes/preregister_ids.rs`
- `crates/2-sema/axle_sema/src/hir_builder/passes/preregister_signatures.rs`
- `crates/2-sema/axle_sema/src/hir_builder/passes/field_layouts.rs`
- `crates/2-sema/axle_sema/src/hir_builder/passes/inheritance_check.rs`
- `crates/2-sema/axle_sema/src/hir_builder/passes/lower_decls.rs`

## See also

- [`overview.md`](overview.md) — full orchestration
- [`../lowering/lower-ctx.md`](../lowering/lower-ctx.md) — LowerCtx state during the walk
- [`../lowering/type-resolution.md`](../lowering/type-resolution.md) — IdTable lookup
