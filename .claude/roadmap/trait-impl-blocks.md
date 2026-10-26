# Trait impl blocks — `impl Type : Trait { method => body }`

> **Status**: design accepted; implementation starts on branch `traitImplBlocks`.
> **Supersedes**: the `impl Self { Type => body }` table, which answered a
> single-method trait and was refused with **E0771** on any other trait.
> **Goal**: one `impl` block per equipped type, inside the trait body, whose
> arms name the contract method they implement — so a trait may declare any
> number of methods and every body has an unambiguous target.
> **Risk class**: a wrong lowering dispatches the wrong body for a concrete
> receiver (a miscompile with no diagnostic), not a missed optimisation.
> **Out of scope**: generic-trait applications (blocked by bound-argument
> binding), blanket `impl _`, the owned-trait representation, and a real
> `dyn` fat pointer. See §13.

---

## 1. Surface

### Grammar

```text
trait-item   := trait-method | trait-impl
trait-impl   := "impl" type ":" IDENT "{" impl-method ("," impl-method)* ","? "}"
impl-method  := IDENT "=>" impl-body
impl-body    := expression | block | "unsupported" STRING
```

- `impl` is the contextual keyword it already is; no new token.
- `type` is the **target**: a primitive, `string`, a `struct` or an `enum`.
  A class is refused (**E0784**): it carries its own `: Trait` clause. Sema
  also rejects a type parameter, a wildcard, a nullable type, a trait object
  and an exception class (§7).
- `IDENT` after `:` is the **enclosing trait's name**, bare. It must resolve to
  the trait being declared; naming another trait is **E0779**. There is no
  supertrait form: a supertrait equips its own types in its own body.
- The block body is a comma-separated list of `method-name => body` arms. The
  method's parameter names come from the contract; the arm body uses them and
  `self` exactly as a method body would.
- `Self` no longer appears: `impl Self { … }` is a parse error carrying a
  migration message (§4).

### Examples

```axle
trait Doubler {
    fn double(self) : i32;
    fn triple(self) : i32;

    impl i32 : Doubler {
        double => self * 2,
        triple => self * 3,
    }

    impl f64 : Doubler {
        double => (self * 2.0) as i32,
        triple => (self * 3.0) as i32,
    }
}
```

A method with a contract default may be omitted; the default is lowered for
that target exactly as it is grafted onto a class:

```axle
trait Named {
    fn name(self) : string;
    fn label(self) : string { return self.name() + "!"; }

    impl i32 : Named {
        name => "integer",
        // label omitted: the default body runs with self : i32
    }
}
```

`unsupported "msg"` keeps its meaning per method: the target satisfies the
bound, a call to that method is a compile error naming the message.

```axle
trait Render {
    fn draw(self) : i32;
    fn resize(self) : i32;

    impl string : Render {
        draw => unsupported "a string is not drawable",
        resize => self.length,
    }
}
```

The old delegation form is gone. A body that delegates is an ordinary call:

```axle
fn twice(n : i32) : i32 { return n * 2; }

trait Doubler {
    fn double(self) : i32;

    impl i32 : Doubler {
        double => twice(self),
    }
}
```

## 2. Why the header names the type and the trait

Inside `trait Doubler`, `impl i32 : Doubler` repeats the trait name. The
repetition buys three things:

1. **One form for generic traits later.** `impl i32 : Source<i32>` is the same
   header with an application; `impl i32` alone would have nowhere to bind
   `T`. Refusing the second form now keeps one spelling.
2. **The block is self-describing.** It survives being quoted in a page or a
   diff, and `grep 'impl i32 : Doubler'` finds it without reading the
   enclosing declaration.
3. **The same header can move to file scope** if external impls with an
   orphan rule are ever added; `impl i32` alone could not.

A class that can carry its own `: Trait` clause keeps it; an `impl` block is
for a target whose declaration is not the place to state the relation
(primitives, stdlib, a type in another unit).

## 3. AST

`crates/0-base/axle_ast/src/declaration/trait_decl.rs`:

```rust
pub struct TraitDecl {
    pub name: String,
    pub generic_params: Vec<GenericParam>,
    pub supertraits: Vec<AxleType>,
    pub methods: Vec<TraitMethod>,
    pub impls: Vec<TraitImpl>,          // was: impl_self: Vec<ImplSelfBranch>
    pub annotations: Vec<Annotation>,
    pub span: Span,
}

pub struct TraitImpl {
    /// The trait named after `:`; sema requires it to be the enclosing trait.
    pub trait_name: String,
    /// The receiver type the block equips.
    pub target: AxleType,
    pub methods: Vec<TraitImplMethod>,
    pub span: Span,
}

pub struct TraitImplMethod {
    pub name: String,
    pub body: TraitImplBody,
    pub span: Span,
}

pub enum TraitImplBody {
    Expr(Expression),
    Block(Block),
    Unsupported(String),
}
```

`ImplSelfBranch`, `ImplSelfBody` and the delegate body are deleted.
`TypePattern` stays: it belongs to `match type`, which still parses the same
four shapes.

`crates/0-base/axle_ast/src/visitor/walk_declarations.rs` walks each block's
target type and each arm's expression/block body, in source order; the
`impl_self` visitors and tests are rewritten in the same change.

## 4. Parser

`crates/1-frontend/axle_parser/src/declarations/structs/trait_decl.rs`.

`parse_trait_body_item` keeps recognising `impl` by spelling. The new parse:

1. consume `impl`;
2. if the next identifier is `Self`, return
   `ERR_IMPL_SELF_RETIRED` — a signposted parse error whose message shows the
   new form, in the shape of `ERR_POSTFIX_BANG_CAPTURE_UNSUPPORTED`;
3. `parse_type()` → the target;
4. `:` then a bare identifier → the trait name;
5. `{` then `IDENT => body` arms, comma-separated, trailing comma allowed;
6. the body uses the existing three forms (block, `unsupported "msg"`,
   expression). The bare-identifier delegate branch of
   `parse_impl_self_body` is deleted: a bare identifier is now an ordinary
   expression (a function value), so a delegation must be written as a call.

`ERR_EXPECTED_SELF_AFTER_IMPL` is deleted with the old form.

## 5. Sema

### 5.1 Validation, at the declaration

`crates/2-sema/axle_sema/src/hir_builder/passes/lower_decls.rs` (`on_trait`),
after the trait's own `HirTypeDef` is installed. Each block is validated in
source order; the first error in a block is reported, then the block is
skipped (no slot, no row, no membership), so a malformed block never reaches
the tables.

| Check | Failure |
|---|---|
| The header trait resolves to the enclosing trait | **E0779** |
| The enclosing trait declares no type parameters | **E0780** |
| The target resolves to a concrete, non-nullable, non-trait type | **E0785** |
| The target is not an exception class | **E0609** (existing) |
| The target does not already implement the trait via a `:` closure | **E0783** |
| Every arm names a contract method | **E0781** |
| No method is answered twice in one block | **E0783** |
| Every contract method has an arm or a default | **E0782** |

The trait's own `generic_params` are in scope when the target resolves, so
`impl Box<T> : …` is refused by E0785 (the target contains a parameter), not
by an unresolved-name error.

### 5.2 Slot reservation

`crates/2-sema/axle_sema/src/hir_builder/passes/preregister_ids.rs`
(`on_trait`):

- one slot per `(block, arm)` and one per `(block, omitted defaulted method)`;
- the key is `naming::impl_method_fn(trait_name, method_name, block_idx)` —
  `"Doubler$impl$double$0"` — where `block_idx` is the block's source-order
  index. The method name makes the two halves match by name; the block index
  keeps two blocks for the same method on different targets distinct.
- `naming::impl_method_fn` is deleted; `crates/0-base/axle_hir/src/naming/member_keys.rs`
  and `.claude/docs/codegen/types/naming.md` follow.

Pass 1 and pass 3 enumerate in the same order (blocks, then arms, then
omitted defaults in contract order). The slot is reserved for an `Expr`,
`Block` or `Unsupported` arm alike: an `unsupported` arm still writes a body
(an error body, §5.3) so the write-once table has no placeholder.

### 5.3 Body lowering

`crates/2-sema/axle_sema/src/hir_builder/type_def/trait_def.rs`
(`TraitImplLowering`):

- for each arm, the contract method supplies the signature, parameter names,
  return type and throws set; the arm supplies the body;
- the receiver shape follows the target's kind:
  - a **struct** target takes the receiver by pointer
    (`with_self(owner, true, ownership)` + `pin_class`), so `self.field` and
    `self.method()` resolve;
  - an **enum** target takes it by value (`with_value_self`), so `match self`
    reads the variant tag;
  - a **primitive**, `string`, or array target takes it by value.
- an omitted method with a default is lowered as an implicit arm, after the
  explicit arms so the default may call one: the same receiver-shape rule,
  the contract default body, the same `impl_method_fn` key.
- `Unsupported` writes the reserved slot with an error body carrying the
  message, and records no callable row.
- the row `ImplMethod { trait_id, receiver, method, function }` is recorded
  for every callable arm.

`convert_impl_method` in
`crates/2-sema/axle_sema/src/hir_builder/function/trait_methods.rs` takes an
`ImplReceiver::{Value, Pointer}`; its old value-only self was correct for
primitives and wrong for a struct.

### 5.4 The tables

`crates/0-base/axle_hir/src/program/model/dispatch_tables.rs`:

```rust
pub struct ImplMethod {
    pub trait_id: TypeId,
    pub receiver: HirType,
    pub method: String,        // new: which contract method this body answers
    pub function: FunctionId,
    pub span: Span,            // new: the arm's span, for E0785
}
```

The `//!` and the struct doc lose the "one row answers a single-method trait"
paragraph: a row is now keyed on the triple.

`GenericsCtx::trait_impl_targets` (`ctx/generics.rs`) keeps
`HashMap<TypeId, Vec<HirType>>`: the bound check asks exact type membership,
and a target joins the list only when its block covers the whole contract
(every arm or default present). A generic trait never reaches this table
(E0780), so no argument vector is needed.

### 5.5 Static dispatch

`crates/2-sema/axle_sema/src/hir_builder/expr/dispatch/calls/traits/trait_fallback.rs`:

- `HirProgram::receiver_impl_method(receiver, method)` is the lookup;
- `try_impl_method` shapes a struct receiver with `value_receiver_as_ptr`
  (a pointer `self`), and is reached from the primitive path and from the
  User-receiver path when no class method resolves.

`crates/2-sema/axle_sema/src/hir_passes/dispatch/prim_bound_dispatch.rs`:
`Retargeter` carries each trait's contract names and resolves
`(trait_id, method_index)` → name → `fid` from its own table.

### 5.6 Dynamic dispatch and boxes

A class is not a block target, so `trait_dispatch_rows` is unchanged: classes
still reach a trait through their `:` clause, and a value type reaches one
through the box.

- `crates/2-sema/axle_sema/src/hir_builder/expr/dispatch/calls/traits/trait_box/mod.rs`:
  - `boxable_shape` accepts a **value type** (struct/enum) equipped by an
    `impl` block, not only one naming the trait in its `implements` closure,
    and a primitive whose block answers every method
    (`impl_answers_every_method`);
  - `synth_declared_boxes` de-duplicates `(trait, receiver)` — the table now
    holds one row per method.
- `.../trait_box/synth.rs`: `resolve_body` looks up
  `(trait_id, receiver, method)` in `impl_methods` for both
  `BoxKind::Primitive` and `BoxKind::ValueType`, then falls back to the
  inherent / grafted-default path for a value type.
- `trait_impl_closure` is derived from `trait_dispatch_rows` keys and needs no
  edit.

### 5.7 Ambiguity

A static call `value.method()` on a target equipped by two different traits
would otherwise pick the first row by table order. That is the
declaration-order rule the language refuses.

New read-only check `hir_checks::impl_method_ambiguity`
(`crates/2-sema/axle_sema/src/hir_checks/…`), scheduled in
`crates/2-sema/axle_sema/src/hir_builder/pipeline/checks_schedule.rs` right
after `trait_conformance`, `requires: &[]` (it reads only the builder-produced
table): group `impl_methods` by `(receiver, method)`; a group naming two
trait ids is **E0785** at the later body's `program.function(fid).span`,
naming both traits.

A call whose receiver is statically typed as one of the traits still resolves
through that trait's dispatch table; E0785 only closes the bare static call
that no type selects.

## 6. Facts

| Fact | Carrier | Sole writer | Window | Freeze | Readers |
|---|---|---|---|---|---|
| Block shape | `TraitDecl.impls` | parser | parse | AST immutable after parse | `preregister_ids`, `lower_decls`, `walk_declarations` |
| Reserved slots | `IdTable` function map | `preregister_ids` | pass 1 | `IdTable` freeze | `TraitImplLowering` |
| Method body | `ImplMethod.{receiver, method, function}` | `TraitImplLowering` | builder pass 3 | program tables frozen before the analyses | `trait_fallback`, `prim_bound_dispatch`, `trait_box::resolve_body`, `synth_declared_boxes`, `trait_dispatch_rows` |
| Bound membership | `GenericsCtx::trait_impl_targets` | `lower_decls::on_trait` | builder pass 3 | builder context dies at the blocking phase | `instantiate::bounds::satisfies` |
| Dispatch row | `HirProgram::trait_dispatch_rows` | `hir_analyses::trait_dispatch_rows` | analysis | frozen before codegen | `trait_dispatch.rs`, `trait_impl_closure` |

No serialisable HIR field changes; the stdlib metadata schema is untouched
(no stdlib `.axle` source uses an impl block).

## 7. Diagnostics

**Removed:** `E0771` (`impl_self_on_multi_method_trait`), its message factory
and its tests. The code is retired, not reused.

**Added** (`error/code.rs`, `error/msg/oop.rs`, the catalogue and the user
error reference):

| Code | Trigger | Message names |
|---|---|---|
| `E0779` `impl_trait_not_enclosing` | the header names another trait | the named trait and the enclosing one |
| `E0780` `impl_generic_trait_unsupported` | the enclosing trait declares type parameters | the trait; the migration is "apply the trait at the type site" |
| `E0781` `impl_method_unknown` | an arm names a method the contract does not declare | the method and the target |
| `E0782` `impl_method_missing` | a required method has neither an arm nor a default | the method, the target, the trait |
| `E0783` `impl_duplicate` | two blocks for one target, or a target that already names the trait in its `:` clause | the target and the trait |
| `E0784` `impl_target_not_concrete` | the target is a class, a trait, a nullable, a type parameter, an array of one, or an exception | the target form |
| `E0785` `impl_method_ambiguous` | one target and method answered by two traits | the receiver, the method, both traits |
| `E0786` `impl_method_duplicate` | one method answered twice in one block | the method, the target, the trait |

`E0609` (an exception cannot implement a trait) keeps its meaning and is
reused for an exception target.

## 8. Codegen

No change. An impl-block body is an ordinary `HirFunction` dispatched as
`HirCallTarget::Function`; a value target reaches the existing box shim.
CONV-001 holds: codegen reads `ImplMethod`, never the AST.

## 9. Formatter

No change. `axle_fmt` re-emits a `trait` verbatim from its source slice
(`is_verbatim_decl`), so the new block is preserved without a Doc-IR builder.
The two pages that say "its `impl Self` table is not rebuilt" are reworded to
"its `impl` blocks are not rebuilt".

## 10. Tests

**Samples to rewrite** (all under `tests/samples/`):

| File | Action |
|---|---|
| `compile_pass/impl_self_primitive_dispatch.axle` | rename `impl_block_primitive_dispatch.axle`, new syntax |
| `compile_pass/impl_self_delegate_dispatch.axle` | rename `impl_block_delegate_dispatch.axle`, delegation written as a call |
| `compile_pass/bounds/primitive_bound_ok.axle` | new syntax |
| `compile_pass/generics/bound_method_through_param_primitive.axle` | new syntax |
| `compile_pass/arrow_arm_syntax.axle` | new syntax (the `=>` spelling it pins is unchanged) |
| `compile_pass/oop/primitive_to_trait_value{,_escaping,_let,_return}.axle` | new syntax |
| `compile_fail/bounds/multimethod_impl_self_primitive.axle` | becomes a `compile_pass` (multi-method now works) or is deleted |
| `compile_fail/bounds/primitive_bound_uncovered.axle` | new syntax |
| `compile_fail/generics/when_bound_unsatisfied.axle` | new syntax in the comment |
| `compile_fail/oop/trait_no_implementor_value_type.axle` | new syntax in the comment |
| `compile_fail/oop/impl_self_on_multi_method_trait_is_e0771.axle` | delete (E0771 is gone); replaced by the multi-method `compile_pass` |

**New samples:**

- `compile_pass/impl_block_multi_method.axle` — two methods on `i32`,
  both called statically and through a bound.
- `compile_pass/impl_block_default_method.axle` — a defaulted method omitted
  by the block, reached through both paths.
- `compile_pass/impl_block_unsupported_method.axle` — one callable, one
  `unsupported`.
- `compile_pass/impl_block_value_type.axle` — a struct equipped without a `:`
  clause, reached directly (pointer `self`) and through a box.
- `compile_pass/impl_block_string.axle` — a string target read by value.
- `compile_fail/oop/impl_block_trait_not_enclosing.axle` (E0779)
- `compile_fail/oop/impl_block_generic_trait.axle` (E0780)
- `compile_fail/oop/impl_block_unknown_method.axle` (E0781)
- `compile_fail/oop/impl_block_missing_method.axle` (E0782)
- `compile_fail/oop/impl_block_duplicate.axle` (E0783)
- `compile_fail/oop/impl_block_target_not_concrete.axle` (E0784, a class)
- `compile_fail/oop/impl_block_method_ambiguous.axle` (E0785)
- `compile_fail/oop/impl_block_duplicate_arm.axle` (E0786)
- `compile_fail/oop/impl_self_retired.axle` (the migration parse error)

**Unit tests:**

- parser: one block, several blocks, several methods, trailing comma,
  `unsupported`, the retired-`Self` message, a missing `:` / `{`;
- AST walker: target type and arm bodies visited in source order;
- `lower_decls`: each new diagnostic; the membership table only for a
  full-contract block;
- `trait_fallback` / `prim_bound_dispatch`: a method name selects the right
  body when two methods share a trait;
- `trait_box`: a struct equipped by a block is boxable and its shims resolve
  per method;
- `impl_method_ambiguity`: two traits on one target is E0785.

Every new diagnostic is proved red by its `compile_fail` sample; every
sample that compiles is also run (`EXPECTED_EXIT` / `ALLOC_BALANCED` where
the shape allocates).

## 11. Migration

| Old | New |
|---|---|
| `impl Self { i32 => self * 2 }` (one-method trait) | `impl i32 : Doubler { double => self * 2, }` |
| `impl Self { i8 \| i16 => body }` | one `impl` block per type |
| `impl Self { i32 => someFn }` | `impl i32 : Doubler { double => someFn(self, …), }` |
| `impl Self { _ => body }` | not supported; enumerate the target types (a blanket form is a separate feature) |
| a multi-method trait with an `impl Self` table | now compiles: one arm per method |

The retired form is a parse error, not a silent reinterpretation.

## 12. Documentation, in the same commit

- `.claude/docs/language/traits-and-generics.md` — the `impl Self` bullet
  becomes the impl-block section; the E0771 row leaves the diagnostics table.
- `.claude/docs/sema/typing/traits-and-generics.md` — the master-summary row
  and the `impl`-branch row.
- `.claude/docs/sema/typing/traits-and-generics/traits.md` — the `impl Self`
  section, the `ImplMethod` key, the box `resolve_body` rule.
- `.claude/docs/sema/typing/traits-and-generics/generics.md` — the bound
  paragraphs and the two limits rows that cite the flat table.
- `.claude/docs/sema/lowering/lower-ctx.md` — `trait_impl_targets` and
  `current_value_self` wording.
- `.claude/docs/sema/pipeline/overview.md` — the pipeline box.
- `.claude/docs/language/enums-and-matching.md` — the `=>` list.
- `.claude/docs/north-star.md` — the "Trait home impls" row: **Shipped**, any
  number of methods.
- `.claude/docs/errors/catalogue.md` and
  `.claude/docs/errors/codes/types-and-members.md` — remove E0771, add
  E0779–E0785.
- `.claude/docs/errors/codes/closures-and-arrays.md` — the `impl Self` mention.
- `.claude/docs/codegen/types/naming.md` — the function-key row.
- `.claude/docs/fmt/README.md` and `tree.md` — the word `impl Self`.
- `docs/src/language/generics-and-traits.md`, `docs/src/recipes/oop.md`,
  `docs/src/errors/errors.md`, `docs/src/language/concept-index.md` — the
  user-facing pages and the E0771 entries.
- `CHANGELOG.md` — **Breaking**: `impl Self` is replaced; migration shown.
  The release commit bumps the version and the README badge.
- `.claude/roadmap/features.md` §5.11.6 — the blanket-`impl Self` entry no
  longer has a syntax; reword it to "blanket impls are a future feature with
  no spelling", or delete it if the structural path is chosen instead.

## 13. Out of scope

- **Generic-trait applications** (`impl i32 : Source<i32>`). A generic bound
  does not bind its type arguments today (`features.md` §116), so the
  application would have no caller to satisfy; the box key
  (`(trait, value)`) would also need the arguments. The header accepts a bare
  trait name only; sema refuses a generic trait with E0780 until §116 lands,
  and the `<args>` spelling arrives with it.
- **Blanket impls** (`impl _`). No syntax; structural conformance remains the
  path for a class.
- **A class as an impl-block target.** Refused with E0784: a class carries
  its own `: Trait` clause, and an order-independent impl edge on the program
  would be needed for the block to reach assignability before the class is
  lowered.
- **Owned-trait representation** (`own Trait`, `shared Trait`, single free of
  an escaping box): unchanged, §5.11.5. The conservative leak stays.
- **`dyn` fat pointer**: unchanged. `dyn Trait` remains a marker over the RTTI
  path.

## 14. Implementation checklist

1. AST: `TraitDecl.impls`, `TraitImpl`, `TraitImplMethod`, `TraitImplBody`;
   delete `ImplSelfBranch` / `ImplSelfBody`; walker + its tests.
2. Parser: the new block, `ERR_IMPL_SELF_RETIRED`, delete the delegate form
   and `ERR_EXPECTED_SELF_AFTER_IMPL`; parser tests.
3. `naming::impl_method_fn(trait, method, block_idx)`; delete `impl_self_fn`.
4. `ImplMethod` gains `method`; doc rewrite.
5. `preregister_ids`: one slot per (block, arm) and per omitted default.
6. `lower_decls` / `trait_def`: `TraitImplLowering` (validation §5.1,
   membership, lowering §5.3, `ImplReceiver`).
7. `trait_fallback` and `prim_bound_dispatch`: the method key.
8. `trait_box`: `boxable_shape`, `resolve_body`, `synth_declared_boxes`.
9. `impl_method_ambiguity` check + schedule row.
10. Errors: retire E0771, mint E0779–E0786, catalogue + user reference.
11. Samples: rewrite the listed samples, add the listed ones.
12. Docs (§12) and the CHANGELOG **Breaking** entry.
13. Definition of done: `cargo fmt --check`, `cargo clippy --workspace
    --all-targets -- -D warnings`, `cargo test --workspace`,
    `cargo test -p axle_cli --test integration`, the watchdogs; the four
    staticlibs built first.
