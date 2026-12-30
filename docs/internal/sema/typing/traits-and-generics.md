# Traits, generics & monomorphisation

**What.** How `trait`, `<T: Bound>` generics, `match type`, trait-typed values and
`@derive` lower through sema.

**Why.** **Sema decides, codegen transcribes**: none of these constructs reaches
codegen as a distinct shape. Each is resolved to an already-handled HIR form.

**How to read it.** A router: pick the page from the question, or find the pass
behind a feature in the master summary.

## Start from the question

| Question | Read |
|---|---|
| How is a trait declared, implemented, checked for conformance? | [`traits.md`](traits-and-generics/traits.md) |
| How is a generic instantiated, a bound checked, a `when` block applied? | [`generics.md`](traits-and-generics/generics.md) |
| How does `match type` or a trait-typed value dispatch? | [`dispatch.md`](traits-and-generics/dispatch.md) |
| Which pass and which HIR form carry a feature? | [*Master summary*](#master-summary), below |

## How to read this folder

Each construct is decided once by a sema pass, which stamps an ordinary HIR form.
Codegen reads that form and does not decide the shape again. The master summary
names the pass for each row.

```
  source construct ──▶ sema pass stamps the HIR form ──▶ codegen reads the form
  generic class        instantiate: one clone per arg list      plain definition
  trait-typed call     bound_dispatch / trait_dispatch rows     direct call or table
  match type           fold_concrete / match_type_fold          no node survives
```

## Pages

| Page | Covers |
|---|---|
| [`traits-and-generics/traits.md`](traits-and-generics/traits.md) | Trait declaration, default bodies, `impl Trait for Type`, conformance checking (E0026/E0029) |
| [`traits-and-generics/generics.md`](traits-and-generics/generics.md) | Full monomorphisation, `<T: Bound>` bound checking, `when` blocks, E0601/E0603 |
| [`traits-and-generics/dispatch.md`](traits-and-generics/dispatch.md) | `match type`, `Trait`, trait-typed fields (E0605/E0709), trait arrays, `@derive` |

## Master summary

| Feature | HIR form | Sema lowering | Codegen |
|---|---|---|---|
| `trait` contract | `HirTypeDef::Trait` | `trait_def.rs`, conformance check → E0026/E0029 | table dispatch, no variant |
| Default method | `has_default` field | `reserve_trait_default_grafts` (pass 1), `fill_trait_default_bodies` (pass 3) | via dispatch row slot |
| `impl Trait for Type { fn … }` | `ImplMethod { trait, receiver, method, function }` rows + `trait_impl_targets` membership | `TraitImplLowering` validates and lowers one body per method | no specialisation |
| Trait-typed receiver | `HirCallTarget::TraitMethod` | dispatch row lookup by `(trait, class)` pair | read `__type_id`, index row |
| `class C extends Base : Trait` | base from `extends`, traits from `:` | E0033 on a class in the `:` list; base-chain walk for conformance | no new code |
| `class : Trait<Args>` | `HirTypeDef::Trait::type_params` + `HirProgram::trait_edge_args` row (read through `edge_args_of`, and `closure_args_of` for a supertrait) | `lower_class_inheritance` records the row, `trait_def` one per supertrait clause; conformance binds `TypeParam(i)` to `args[i]` before comparing | no new code |
| `for (x of it)` over an `Iterator<T>` / `Iterable<T>` class | an ordinary `while` over the class's own methods | `loops::for_of_iteration` writes AST, recognition reads the declared methods | no new code |
| Trait super-trait | trait chain | `trait_chain_reaches` walk for subtyping | unchanged |
| Box-on-coercion | `HeapAlloc<box>` synthesised class | `try_box_coercion` at argument/field/return boundaries | unbox shim, zero ABI |
| Generic monomorphisation | `TypeParam` → concrete type | `BodySubstituter` rewrite per instantiation | skip template bodies |
| Generic stdlib class | `generic_body` in metadata | synthesise per use, monomorphise locally | local `define`, no external |
| Bound satisfaction | 3-path check | `class_declares_trait` ∪ a value type's `:` closure ∪ `trait_impl_targets` | via dispatch row |
| Primitive bound call | `HirCallTarget::TraitMethod` | `bound_dispatch` retargets to the impl-block body | static dispatch |
| `when T is Bound` blocks | gated methods on `class_when_methods` | materialise at instantiation via `when_materialise` | method table only for satisfied bounds |
| `match type` — concrete | folded at lowering | `fold_concrete` per arm, no node survives | N/A |
| `match type` — abstract | `HirExprKind::MatchType`, typed by its first non-`unsupported` arm | carried to instantiation, `match_type_fold::fold` at instantiation | skipped in template |
| `match type` — abstract after substitution | `HirExprKind::MatchType` kept | deferred by `fold`; the generic-fn copy keeps `type_params`, `respecialise` cuts the concrete copy when the caller is instantiated | skipped like a template |
| trait name used as a type | the named trait type (`HirType::TraitObject` when written with arguments) | ordinary type resolution, no HIR variant of its own | same as trait dispatch |
| Zero-declarer trait use | E0605 rejection | `value_trait_use` check post–dispatch-rows | unreachable |
| `Trait` field — boxed | normal, no gate | coerced on store | works, conservatively leaked |
| `Trait` field — class declarer | E0709 rejection | `trait_field_gate` detects via `trait_box_rows` | ownership undefined |
| `Trait[]` literal | coerced elements | `array_init_with_target` + `try_box_coercion` per element | box/class pointer per slot |
| `@derive(Trait)` | synthesised method members and a `: Trait` supertype | parse-time expansion, normal lowering | normal method table |
| Derived classes + bounds | `class_declares_trait` path through the posted `: Trait`, base chain included | none | via dispatch row |

## See also

- [`assignability.md`](assignability.md) — the subtyping relation traits and `Trait` ride on
- [`../../overview/crate-layout.md`](../../overview/crate-layout.md) — why a trait reuses the trait representation rather than a new layer
- [`traits-and-generics/traits.md`](traits-and-generics/traits.md#limits--uncabled), [`traits-and-generics/dispatch.md`](traits-and-generics/dispatch.md#limits--uncabled) — the open items of the trait surface
- [`../../errors/catalogue.md`](../../errors/catalogue.md) — error codes E0001, E0014, E0026, E0029, E0030, E0033, E0601–E0610, E0714–E0718, E0780–E0786, E0800–E0803
