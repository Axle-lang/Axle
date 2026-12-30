# Stdlib class synthesis

**What.** How sema turns a stdlib class, trait, enum, struct or generic
application named by user code into a definition of the program being compiled.

**Why.** The stdlib metadata blob is the only description of the library a user
unit has. Each stdlib name must become a program-local `HirTypeDef` whose layout,
constructor shape and FFI symbols match what the library was compiled against.

**How to read it.** [How it works](#how-it-works) gives the sequence; the generic
instantiation and value-type sections cover the two harder cases. The roster
below names the files, and the Limits table lists what is not wired.

## In the code

| Question | File (under `crates/2-sema/axle_sema_lowering/src/hir_builder/`) | Entry point |
|---|---|---|
| A class or exception | `stdlib_class/synthesize.rs` | `synthesize` |
| An enum or struct | `stdlib_class/synthesize_struct.rs` | `synthesize_value_type` |
| A trait | `stdlib_class/synthesize_trait.rs` | `synthesize_trait` |
| A generic application | `stdlib_class/instantiate/` | `try_instantiate` |
| The exception closure | `synthesis/mod.rs` | `close_exception_hierarchy` |

`hir_builder/stdlib_class/` synthesises the types of stdlib classes that user
code references without an explicit `use`. It is split into role-specific
sub-modules:

```text
stdlib_class/
├── mod.rs                   — entry / dispatch (also: `synthesize_module_namespace`
│                              for `use std::module` reachability)
├── free_function.rs         — synthesise prelude free functions
├── generic_template.rs      — rebuild a generic class template from carried bodies
├── abstract_instances.rs    — mint the abstract instances a carried class names
│                              (`HirClassExport::abstract_instances`) before its
│                              fields and bodies resolve them
├── body_remap.rs            — remap carried-body ids onto the user program
│                              (`remap_stdlib_body` + `MethodSlotRemapper`)
├── native_fn.rs             — wrap `#[axle_native]` declarations
├── register.rs              — the four constructor shapes a synthesised class gets
│                              (native `_new` stub, exception `(message)` body,
│                              external `__ctor`, defined empty ctor)
├── ctor_shape.rs            — what those four share: how `self` crosses the ABI,
│                              which `method_tables` key the ctor is filed under,
│                              how the user arguments become parameters
├── definition.rs            — the parts of the type definition itself: the reserved
│                              placeholder, the lowered fields, the provenance stamp,
│                              and the retraction that leaves a class dispatching nothing
├── register_dtor.rs         — bind the `drop()` a non-generic class declares as an extern
│                              `Destructor` linked to the `__dtor` compiled into
│                              `stdlib.bc`, so the registry reports it and `synth_destructors`
│                              synthesises none
├── register_methods.rs      — register each synthesised class's methods as functions;
│                              a method it cannot register abandons the whole table
│                              (a compacted one would mis-seat every later overload)
├── handle_verdict.rs        — the heap-vs-handle discriminator: does the class declare
│                              a native instance method (read by the k-th occurrence,
│                              as the method table is)
├── synthesize.rs            — build the HirTypeDef::Class / ::Exception from metadata
├── synthesize_struct.rs     — build the HirTypeDef::Struct from metadata, plus the
│                              one door (`synthesize_value_type`) an annotation uses
├── synthesize_trait.rs      — build the HirTypeDef::Trait from metadata
│                              (also hosts `synthesize_enum`)
├── synthesize_const.rs      — turn a `HirConstExport` from the metadata into a
│                              global of the consuming program
├── type_ref.rs              — turn `HirTypeRef` (metadata) into `HirType`
└── instantiate/
    ├── mod.rs               — `try_instantiate` orchestrator (+ `Resolved`, its twin
    │                          for arguments already resolved)
    ├── args.rs              — resolve and validate a generic application's type
    │                          arguments, and classify one applied to a type
    │                          parameter; `mono_dimension_in`
    ├── build.rs             — mint one instance from a template (`Template`,
    │                          `Build`): fields, method clones, tables, cache
    ├── rebinding.rs         — abstract instance → concrete instance, class and
    │                          function ids, for one instantiation
    ├── queries.rs           — `method_substitution`, `wrap_class_or_handle`
    ├── method_clone.rs      — clone a method body per instantiation
    ├── body_subst.rs        — `BodySubstituter`: substitute type params inside a body
    ├── match_type_fold.rs   — collapse concrete `match type` nodes
    ├── element_ownership.rs — per-instance element co-ownership / reclaim rewrites
    ├── element_reclaim.rs   — the reclaim half: the per-slot drop before an
    │                          overwriting store, and how the container acquires
    ├── slot_ownership.rs    — what one container slot owes when its element goes
    │                          away; the table both reclaim halves read
    ├── mint.rs              — which `HirTypeDef` an instantiation pushes
    ├── respecialise.rs      — re-specialise generic free-function calls inside a
    │                          body whose type parameters were just substituted
    ├── free_fn.rs           — generic free-function monomorphisation
    ├── bounds.rs            — bound enforcement (E0601) + the E0604 gate
    ├── table_rebuild.rs     — rebuild the instance's method table
    ├── when_materialise.rs  — instantiation-trigger decision
    ├── subst.rs             — substitute type params in signatures
    └── fuse_entries/        — fuse two parallel type-parameter arrays into one
                               array of pairs, per instantiation
        ├── mod.rs           — the fusion and the `entries` array it produces
        ├── verify.rs        — is every use of the fused pair one the rewrite handles?
        └── rewrite.rs       — re-point the cloned bodies onto the fused array
```

This listing is the roster with a one-line reason each; the **inventory** — every
file with its size, regenerated and gated — is the `stdlib_class/` block of
[`../tree.md`](../tree.md). A file added here and not above is caught there, not
by a reader noticing.

## The need

Checked exceptions (`IOException`, `NullPointerException`, …) are declared in `axle_stdlib/axle/lang/lang.axle`. User code writes:

```axle
fn main() : void ! IOException { ... }
```

without `use std::lang::IOException`. Sema must therefore synthesise a class reference on the fly.

Same for the auto-imported classes listed in `prelude.toml::[builtin_classes]` —
the few that hold state between calls (`Random`, `ProcessBuilder` / `Process`)
plus `Console`, and the two conversion facades `Float` / `Char`, which keep only
the producers (`Float::parse`, `Char::fromI32`), because the primitive method
surface admits `f32` and `char`.

A class earns that slot by holding state; an operation about a single value is a
method on the value
([`../../language/types.md`](../../language/types.md#methods-on-primitive-values)),
and one with no receiver to invent is a free function of its module.

## How it works

A name flows through one of these branches.

```text
name written in user code (annotation, catch, throw, `!` clause, call)
        │
        ▼
stdlib metadata lookup
        ├── class / exception  ──► synthesize.rs      reserve TypeId, lower parent,
        │                                             fields, ctor, method tables
        ├── trait              ──► synthesize_trait.rs
        ├── enum / struct      ──► synthesize_value_type (one door, two synthesisers)
        └── miss               ──► stdlib_metadata_unknown_type (E0001)

generic application ──► instantiate/   clone the template per concrete arguments
```

1. When `resolve_type` or a `catch e : X` encounters a `Named { "IOException" }` not resolved locally, `type_ref::lower_type_ref` checks `stdlib_meta.find_class_any_module("IOException")`.
2. If found, `synthesize::synthesize` materialises a type-def in the current
   program — a `HirTypeDef::Exception` when the export carries `is_exception`
   (or its parent is already throwable), a `HirTypeDef::Class` otherwise —
   registers it in the `IdTable` at a new `TypeId`, and returns
   `HirType::User(id)`.

   The flag is the `exception` keyword's verdict, written by the stdlib /
   runtime build; the circuit is read, never re-derived from the class's name.
   `HirProgram::class_is_throwable` reads the variant directly.
3. If no class matches, the same path falls back to `stdlib_meta.find_trait_any_module(name)` and calls `synthesize_trait::synthesize_trait` — stdlib functions taking a trait receiver (a `Channel` receiver, a method reached through a `Closeable` bound, …) reach this fallback. Only after both lookups miss does sema raise `stdlib_metadata_unknown_type`.
4. **Inheritance.** `synthesize` prepends the immediate base class's field layout to the child's own:

   - A re-declared name takes over the inherited slot, at its position (`BaseLayout::flattened`,
     the door a user class goes through too).
   - `synthesize` reserves the class's `TypeId` and registers its name
     **before** lowering the parent and the field types — the same discipline as
     the trait and enum synthesisers — so the `lookup_type` short-circuit
     answers every reference back to the class in progress (a field typed as
     itself, a method taking its own class) with the reserved id.

     The one re-entry it refuses is a hierarchy that cycles through `extends`:
     `SynthesisGuards` holds the names whose **parent lookup** is running
     (`LowerCtx::with_extends_lookup`), and a parent `parent_layout_block`
     answers `ParentBlock::CyclicExtends` for is reported
     (`stdlib_metadata_class_cycle`, a malformed blob) and dropped, because its
     placeholder would hand the child an empty layout with nothing red.

     The name is inserted around that single lookup and removed after it, not
     around the whole of `materialise`: the field walk and the method table
     re-enter `synthesize` for every type they name, and a *descendant*
     reached that way — `class A { next : B }` with `B extends A` — would read
     a marker left standing as a cycle and lay `B` out as a root with none of
     `A`'s fields.
   - Example: `exception HttpException extends IOException { code: i32, … }` builds `[message, code]`, not dropping inherited `message`.
   - Inherited entries are attributed to the call-site span (the user reference triggering synthesis), not the parent's source span.
5. The resulting HIR is indistinguishable from a locally-declared class — codegen can emit `__ctor` / `__dtor` / method calls normally. Traits yield a `HirTypeDef::Trait` with method signatures only ; bodies live in the implementing class.
6. **One name, one id, across crates.** The name table is per-crate and is
   cleared between crates; `program.types` is not.

   `LowerCtx::synthesized_type` is the four synthesisers' shared step, taken
   **after** the metadata lookup confirms the name is a stdlib export: it finds
   a type already synthesised for the name in `program.types` and re-registers
   its id in the current crate's table, so a later crate finds it instead of
   minting a second id for one name.

   Gating on the metadata keeps a user type from being bound by bare name across
   a crate boundary.

### What triggers synthesis

A stdlib name is materialised the first time the unit mentions it, from any of:

- a type annotation or a `catch e : X` (`type_ref::lower_type_ref`);
- a `!` error-set clause — every signature's clauses are resolved **before any
  body is lowered**, which is why a throwable named on a signature is already
  in the table by the time a body constructs it;
- a `throw X(...)` whose class is named nowhere else. One caught where it is
  thrown has no `!` clause anywhere, so the `throw` is the first mention in the
  unit, and `new_expr` needs the type registered before it can build the
  construction. `stmt::exceptions::lower_thrown` completes the lookup that
  already proved the name was a class — idempotent for one already synthesised,
  and unreachable for a name the metadata does not know;
- a call resolving to a stdlib free function, including every
  [primitive-receiver method](ast-to-hir-contract.md) — `x.sqrt()` pulls
  `__f64Sqrt` in through `free_function::synthesize`, which refuses a qualified
  `Class.method` key by construction, so the target of such a row can only ever
  be a top-level free function.

A guard for any of these must not depend on **who else** in the standard library
happens to mention the name: a class with a method declaring `! X` pulls `X` in
as a side effect, for free and for every user, which is enough to hide a hole in
one of the paths above.

### A name the program declares itself

The prelude is injected, not imported: `synthesize_prelude` materialises every
`[builtin_classes]` entry before any crate is read, so a program declaring one
of those names competes with a class it never asked for.

The rule is one line — **the prelude does not offer a name the program
declares** — and the place it is applied is what keeps it sound: the filter is
on the prelude's **candidate list** (`LowerCtx::owns_prelude_type`), not inside
`synthesize`.

That distinction is the whole of it. `class Console` is accepted, because
nothing in the library needs a `Console`.

`class Process` is not: materialising `ProcessBuilder` pulls `Process`, the
library's one is the only type its own definition can mean, and the declaration
therefore reads the `E0003` any duplicate earns — better than a `Process` that
silently means two different types in one program, which is what a filter inside
`synthesize` produced.

Filtering the candidates says exactly what the compiler is entitled to say: it
does not *inject* this name, and whether the library still *needs* it is a
question the class's own definition answers.

A name reached through an **explicit `use`** (`use std::collections::HashMap;`
beside `class HashMap`), and one a library class needs, are both refused, and
the refusal is taken as a **whole**: `LowerCtx::reserve_declared_type` reports
the `E0003` and reserves nothing for it, and records the refusal, so that
`LowerCtx::declared_type_id` leaves the declaration alone in pass 3 — the
verdict is taken **once**, read where it is needed.

Pass 3 cannot re-derive it for itself: it walks the AST again, the name still
resolves — to the library's class — and a pass that took the id it found would
lower the declaration over that class and then ask for method tables the refusal
never registered.

The set of names the program declares is **one set over the whole program**, not
one per crate, because the prelude is materialised once ahead of every crate and
so is what it declines.

The consequence is worth stating: in a workspace, a crate declaring
`class Console` removes the eager prelude `Console` for its siblings too, and
one that still wants the library's takes it through the lazy path a `use` and a
signature share.

The alternative — deciding per crate — would give two crates one name and two
meanings, which is what a program is not allowed to have.

### Naming an exception admits the ones below it

The triggers above are all *mentions*, and an exception a program never mentions
is one it can still receive: a method declaring `! IOException` may raise a
`FileNotFoundException`, and a `catch e : IOException` accepts it.

Both halves of that acceptance are built from the exceptions present in
`program.types` — `hir_analyses::dispatch::subclass_closure` links the ids a
catch arm compares, and `main`'s prologue registers each one under its name,
which is how the runtime turns the *name* a stdlib body raises through
`axle_native_throw` back into an id.

A descendant nobody mentioned is in neither: the raise resolves to no id,
matches no clause, and the program aborts where the source wrote a handler.

So the set is closed downward. `synthesis::close_exception_hierarchy` walks the
exceptions the program holds and materialises every stdlib exception below each
of them, read off `StdlibMetadata::exception_subclasses` — which answers from
`HirClassExport::extends`, written transitively by the stdlib build, so a
grandchild needs no second round.

It runs **after** every crate is lowered and **before** the freeze, and both
halves are load-bearing.

After, because a name the unit declares itself is registered by then, so
`synthesize` hands back that declaration instead of a second one from the
metadata — `std/lang`, which declares this very hierarchy, is compiled by this
same path and would otherwise collide with itself (E0003).

Before, because the ids it mints still have to land in a table open to them.

The cost is what a handler needs and nothing more: a program that catches
nothing registers nothing, so its binary is unchanged.

### Class shapes (handle / exception-heap / regular-heap)

A field-bearing stdlib class is synthesised in one of three shapes:

The **handle-vs-regular** verdict is `declares_native_instance_method` (see "The handle discriminator" below). It drives the allocation, so an error in either direction miscompiles.

- **Native handle class** — declares at least one `extern "C" fn m(self, …)`.
  Added to `stdlib_handle_classes`, so the instance lowers to an `i64` registry
  handle; `new C()` calls the native factory `__axle_stdlib_<stem>_C_new`
  (`register_synthetic_ctor`), each method calls
  `__axle_stdlib_<stem>_C_<m>(handle, …)`.

  Backed by Rust `#[axle_native]`.

  The synthesised ctor carries the declaration's `ctor_throws` like the
  regular-heap ctor does, and `axle_stdlib/build.rs` refuses a handle class
  whose constructor declares one: the `_new` edge misses the ctor index by
  construction and `may_throw` exempts it only while that set is empty
  ([`../analyses/effects.md`](../analyses/effects.md)).
- **Exception heap class** — declared with the `exception` keyword (`is_exception_heap`),
  stamped as the distinct `HirTypeDef::Exception` variant. A heap struct;
  `register_exception_ctor` synthesises a real `self.message = message` ctor
  body so `super(message)` links.
- **Regular heap class** — declares **no** native instance method; its ctor and
  methods are Axle bodies compiled into `stdlib.bc`.

  Not a handle: the instance is a heap struct pointer, `new C()` runs the
  standard `lower_alloc` + `call_ctor` path, and `register_external_ctor`
  registers an **extern** `Constructor` bound to the `__ctor` symbol `stdlib.bc`
  exports. Methods reuse `synthesise_native_fn` (the mangled extern resolves
  against the compiled body).

  `StringBuilder` (`axle/text/text.axle`) is the first such class.

  Two enablers make the symbols line up: `build.rs::rewrite_stdlib_names`
  mangles a non-generic `Class::__ctor` through `mangle_method`, and
  `type_ref::lower_type_ref` collapses a doubled `HeapOwned` (a class name
  already resolves to `HeapOwned(User)`, so a metadata `HeapOwned<Class>` return
  must not stack a second wrapper).

  The external-ctor path covers non-generic classes; a generic class with a
  compiled body is synthesised through the monomorphisation path below.

### The handle discriminator

`synthesize` reads the class's **native instance surface**: a class is a native
handle class iff it declares at least one `extern "C" fn m(self, …)`
(`is_native && !is_static` on the method's `HirFunctionExport`).

That declaration *is* the handle receiver ABI — the paired Rust shim takes the
`handle : i64` as its first parameter, and the FFI coherence check in
`axle_stdlib`'s build fails otherwise — so such a class cannot have struct
instances.

The verdict is stamped once, on `HirProgram::stdlib_handle_classes`; codegen
only reads it (CONV-001).

Guard: `test_synthesize_handle_class_with_axle_facade_method_stays_handle`,
`test_synthesize_body_bearing_class_with_handle_field_is_regular`,
`test_synthesize_native_overload_behind_an_axle_body_keeps_the_handle_verdict`
(`stdlib_class/synthesize_tests.rs`).

Two discriminators are wrong, in the two opposite dangerous directions:

- *"has no Axle-body method"* misses in the **regular→handle** direction: a
  pure-Axle façade over a sibling `extern "C" fn …Raw` (the shape an enum-typed
  builder needs — `setMethod(m : HttpMethod)` delegating to
  `setMethodRaw(m : i32)`) is an Axle body, so it would flip a handle class onto
  the struct-alloc path and let `new C()` hand codegen a struct whose handle
  slot is never written by the native factory.

  An Axle-bodied instance method on a class that also has native instance
  methods is the same trap.
- *the field shape* misses in the **handle→regular** direction: a regular
  class may itself carry a lone `handle : i64` — `FileInputStream` holds its
  libc `FILE*` there — while every method is a compiled Axle body.

A `static extern "C" fn` is not evidence either: it carries
no receiver, so it says nothing about how an instance crosses the FFI.

The verdict reads the metadata the way `register_methods` does: the class's
`methods` list names each overload once in declaration order, the module's
function list carries one entry per overload under the same qualified key, and
the k-th declared occurrence of a name is the k-th entry
(`lookup_function_nth`).

A first-match lookup would answer for every overload of a name from its first
entry, so an `extern "C" fn` instance method declared behind an Axle body of the
same name would leave the class on the struct-alloc path while its method table
carried a handle-receiver shim — the two readers would disagree about one list.

A handle class whose *entire* instance surface is Axle façades (no `extern "C"
fn` left to key on) reads as regular. Nothing in the metadata distinguishes it:
the fact lives in the Rust side's `_new` shim, which `HirClassExport` does not
carry. See the Limits table at the end of this page.

### The ctor table key (`"new"` vs `"__ctor"`)

Every ctor synthesiser routes its `method_tables` key through the single
`ctor_shape::ctor_table_key`, so the dual-key convention can never silently
disagree across the ctor forms.

A **handle class** has no mangled `__ctor` — only a native `_new` symbol — so
its ctor keys under `abi::stdlib_naming::CTOR_METHOD_KEY` (`"new"`), the slot
the handle-`new` lowering probes.

Every other class (exception roots, body-bearing regular heap classes, generic
reconstructions) keys under `naming::CTOR_NAME` (`"__ctor"`), consulted by
`read::class::site_constructor` and `check_ctor_signature_on`.

Deciding by handle-class-ness mirrors `ctor_self_param`: a heap ctor keyed under
`"new"` (or vice versa) would make `new Class(args)` unresolvable.

### Constructors and native methods

The ctor forms are built in `stdlib_class/register.rs`; a native method in
`stdlib_class/native_fn.rs`. Each runs under `with_saved_fn_counters`, because
synthesis happens mid-lowering of a real function (`new HashMap()` inside
`main`) and a leaked counter makes the next user `let` collide on `LocalId(0)`.

| Decision | Why | What goes wrong without it |
|---|---|---|
| Register under `Class::__ctor` | `check_ctor_signature` reads it to validate `new Class(args)` arity | The arity check finds no constructor |
| Carry the declaration's `throws`, never default it | `may_throw` reads it off the ctor | An empty set claims `new C()` cannot raise |
| Resolve ctor `throws` from names (external ctor) | A stdlib module is compiled alone, so a cross-module exception is `HirType::Error` in its HIR | The ctor reads as infallible: no landing pad at the call site, and a `throw` in its body lands nowhere |
| Exception ctor: `SelfExpr` as the assignment receiver, heap-lowered classes only | The ctor-init analysis and the field-write path recognise it like a hand-written body; the `message` GEPs address a struct pointer | The message is never stored, or the ctor is built for a handle class |
| External ctor: `link_symbol` is the mangled `__ctor` | Codegen reads `link_symbol` before `name`; the body is compiled under that symbol in `stdlib.bc` | An undefined symbol at link time |
| Table entry is `Public` | A constructor is reached by `new C()`, not through a name the visibility ladder governs | Visibility refuses `new` |
| Native method: `name` is the qualified key, mangled symbol in `link_symbol` | Every other method carries the qualified key | A bare name reads as a different member than a user function of the same name |
| Native method: params follow the metadata, `self` typed plain `User(class)` | A handle class lowers it to `i64`; a static has no `self` | The stub's signature disagrees with the native shim |
| Native method: `returns_borrowed_field` feeds `stdlib_opaque_returns` | A bodiless stub cannot infer "an `is_native` return is fresh" | A method returning a receiver field is freed: a glibc abort. Keying on `!is_native` is too wide, it demotes Axle-bodied producers |
| `Thread.join` is registered in `reraises_captured_exception` | The one place the class and method pair is in hand | A captured exception is never re-raised at the join |

### Module-namespace reachability (`use std;` / `use std::concurrent;`)

`synthesize_module_namespace` (in `mod.rs`) walks every function the namespace
covers and pulls a function in iff **every** user-type reference in its
signature is synthesisable — the metadata answers that as one question,
`declares_type_anywhere`, over its three type namespaces: class, trait, and
value type (enum or struct).

A function whose signature bottoms out in something the blob does not carry as a
type — a type alias — stays reachable only through an explicit
`use std::module::fn;`.

The question is asked of the metadata rather than spelled as a disjunction at the call site. A call site that lists the type namespaces itself answers "no" silently for any namespace it does not list, so a new namespace added to the metadata would be missed wherever the list was copied. One metadata query covers every namespace at once.

## Generic instantiation — full monomorphisation

For generic classes like `ArrayList<T>`, sema clones methods per instantiation:
- `ArrayList<i32>.add(i32)` → new `FunctionId` cloned from template, signature substituted
- `ArrayList<string>.add(string)` → another `FunctionId` cloned, another signature

The `GenericsCtx::instances` cache is keyed on the **concrete type-argument
tuple**, not on an ABI dimension. The `InstantiationKey` renders that tuple
through `HirType`'s derived `Debug`, which is structurally injective (pinned by
`test_instantiation_key_*` in `instantiate/tests.rs`).

So equal forms share one id, and every `match type` arm's structural `==` against
a `User(TypeId)` scrutinee stays exact.

`ArrayList<File>` and `ArrayList<Socket>` are **distinct instances**, each with
its own real `type_args` (the value `method_substitution` returns to type
generic-method returns).

Nothing collapses to a shared `_i64` instance, and the return type is never
frozen across uses. FFI mangling maps each arg to a mono dimension *for the
symbol name only*; the instance identity is the concrete type-argument tuple.

For the **pure-Axle generic stdlib classes** (`HashMap`/`HashSet`/`ArrayList`)
the cloned methods are not stub signatures linking precompiled `stdlib.bc`
symbols: their full bodies travel in the metadata and are monomorphised +
emitted into the user module locally. See
[`stdlib-generic-monomorphisation.md`](stdlib-generic-monomorphisation.md).

A nested occurrence (`Shared<Model<i32>>`, `Model<i32>[]`) is rewritten to the
instance's pretty name and resolved through the name table:
- The instance cache spans the merged program while the name view is cleared
  between crates, so a reuse that skipped the name binding left a dependent
  unable to name what its dependency had already instantiated.
- The memo and its per-crate projection are served by one door:
  `LowerCtx::cached_instance` (hit) and `LowerCtx::remember_instance` (mint)
  both bind the name through `IdTable::bind_instance_name`. The cache fields of
  `GenericsCtx` are private to `ctx/generics.rs`, so no caller can read the memo
  without leaving the trace a mint leaves.
- `bind_instance_name` is idempotent: a name either view already holds is kept.
- `types::named_instance` refuses a rewritten occurrence whose name the table
  does not hold, as an internal E0001 rather than a user "undefined type".
- A shape added to `TemplateShape` reaches `crates/2-sema/axle_sema/tests/pipeline/workspace.rs` through
  `TemplateKind`, whose exhaustive matches break until the shape has a fixture.

A `GenericsCtx::depth` counter bounds `try_instantiate` recursion at
`axle_common::limits::MAX_INSTANTIATE_DEPTH` (64) — a self-referential generic
such as `class Bad<T> { x: Bad<Box<T>>; }` is rejected with
`E0001 generic_instantiation_too_deep` before it blows the stack.

### A generic class applied to its own type parameter

`class Box<T> { inner : Wrapper<T>; … }` names `Wrapper` on an argument that is
not a type yet. `HirType::User(id)` carries no arguments, so the application
cannot be left as a reference to the `Wrapper` template: that erases `T`, and
`new Wrapper<T>(…)` would allocate a template whose bodies are never emitted.

It is minted instead as an **abstract instance** — `Wrapper<T0>`, a real class
cut from the template like any other (`args::Site::defer` classifies through
`Resolution::open`, `build::Build::instance` mints) whose `type_args` still name
the enclosing class's parameters.

Its methods are cloned with those parameters substituted in, so the body of
`Box<T>` type-checks against `Wrapper`'s actual members: a `Pair<K, V>` holding
`Wrapper<V>` reads `V` back, not `Wrapper`'s own first parameter.

An abstract instance is never emitted, and neither is the template itself.
`HirProgram::is_open_generic` answers `true` for both, and it is the question
asked by whoever lists what runs: `hir_analyses::template_body` stamps their
methods `is_template_body`, `synth_destructors` and `trait_dispatch_rows` skip
them.

A row for either would send a trait call to a function nobody defines.

`HirProgram::class_is_abstract_instance` (closed over nested applications,
`Wrapper<Pair<T, T>>`) is the narrower one: `method_substitution` does not
substitute its `type_args` a second time — its signatures were substituted in
the enclosing class's parameter space when it was cut.

Its bound check (`<U: Ord>`) and its flat-ABI check wait for the concrete
instance.

Each instantiation of the enclosing class then **rebinds** the abstract
instances its template names (`GenericsCtx::abstract_uses`, recorded while the
class is lowered, dependencies first).

`rebinding::Rebinding::of_template`
instantiates the concrete counterpart of each — `Box<i32>` asks the cache for
`Wrapper<i32>` — and `BodySubstituter` rewrites class ids, function ids
(constructor, methods, allocation `ctor_fid`), field types and the field layout
through it.

An instance and its abstract counterpart are cut from one template, so every
method keeps its slot: the `MethodId` and field index already in a body stay
right.

When the arguments are themselves abstract (`Mid<T>` applied inside `Outer<T>`),
the same walk yields abstract instances in the caller's space, which is what
makes a chain of any depth resolve.

A generic function names abstract instances the same way (`new Worker<K>(k)` inside
`fn body<K>`). `GenericOwner` is the declaration a type parameter belongs to:

| Owner | Its uses are recorded | They are rebound by |
|---|---|---|
| `Class(TypeId)` | while its members are lowered | `build::Build`, once per instance |
| `Function(FunctionId)` | while its signature and body are lowered | `free_fn::instantiate`, once per set of arguments |

A copy of a function cut at an argument that is still open records its own uses
(`Rebinding::carry_uses`): `respecialise` cuts the next copy from that one, and
rebinds what it names.

Two applications keep the template as their answer: a class applied inside
**itself** (`Node<T>` in `Node<T>` is the instance being cut, and instantiation
retargets the template id onto it), and an application outside a class body (a
generic function, a trait).

The library's own build mints abstract instances like any compilation, and a
generic stdlib class that names one lists it in
`HirClassExport::abstract_instances` — name, template, arguments, and the stdlib
build's method slot names, dependencies first.

`abstract_instances::mint_all` mints each entry as a use of the class before its
fields, signatures and carried bodies resolve (their name tables name the
instance by its declared name), and the slot remap retargets a call on the
instance through its own slot table, since the user-side method table does not
share the stdlib build's order.

`OptionalCell<T>` in `std/core/util` holds an `Optional<T>` and is the class
that exercises it. A **struct** applied to a type parameter is refused
(`generic_struct_forwarded_params`) because its layout is the instantiation.

A generic function called with a value typed `Wrapper<T>` inside `Box<T>` is
refused by name (`generic_call_on_open_class_argument`): its specialised copy
would have to be rebound too.

## Traits

Stdlib traits are stored in `StdlibMetadata.modules[*].hir.traits: Vec<HirTraitExport>` and are reachable via `lookup_trait(module, name)` / `find_trait_any_module(name)`. Implementing-class metadata holds trait names in `HirClassExport.traits`, so `class X : Closeable` validates against the actual stdlib `Closeable` signature, not opaquely.

`synthesize_trait` mirrors class synthesis:

1. Reserve `TypeId` and register the name early so recursive method-signature lowering resolves self-references.
2. Lower each method through `with_saved_fn_counters` (param-id allocation is local to the method; see also `register::register_synthetic_ctor` and `native_fn::synthesise_native_fn`).
3. Back-fill `methods` + `extends` slots once every nested signature resolves.
4. Parent traits recurse transitively; each recursive call is idempotent and counter-safe.

| Decision | Why | What goes wrong without it |
|---|---|---|
| The id joins `trait_type_ids` | A later signature must know the name denotes a trait and build a `HirType::TraitObject` | A trait reference lowers as a class |
| Method params are the contract arguments only | The receiver is implicit, as in the local-trait lowering and the metadata extractor | Every `recv.method()` call site expects one argument too many |
| Throw names go through `resolve_throws_names` | It synthesises the exception class on demand and reports an unknown type | Diagnostics differ from native `throws` methods |
| A defaulted method stamps only `has_default` | The body is grafted per implementing class | Conformance rejects a class that omits the method |

## FFI mangling

A synthesised stub's `name` is the qualified `Class.method` — the same key the
metadata is read by, and the form every other method in the program carries — and
`link_symbol` holds the mangled symbol codegen emits. A reader that means the
member asks `HirFunction::member_name`, never the qualified spelling.

Cloned methods carry the mangled name
`__axle_stdlib_<mod>_<Class>_<dim>_<method>`, where `<dim>` is one of the
mono-dimension tags
`axle_hir_core::ty::repr::dimension::MONO_DIM_{I32,I64,F64,STRING,U32,U64}` (mirrored by
`axle_common::abi::stdlib_symbol::MONO_DIMS`) — the dimension keys the *symbol
name only*; the instance identity is the concrete type-argument tuple (see the
generic-instantiation section above).

The qualified `"Class.method"` export/resolution key goes through the
`axle_hir_core::naming` helpers (`qualified_method_key`), never a hand-spliced
string. See the [`axle_stdlib` README](/crates/5-stdlib/axle_stdlib/README.md) for the FFI detail.

## Value types: `enum` and `struct`

A stdlib `enum` and a stdlib `struct` are named the same way in a signature
(`mode : FileOpenMode`, `opts : RequestOptions`) and a site resolving a type
annotation has no reason to know which it named. So the two synthesisers sit
behind one door, `synthesize_value_type`, and the export's own `kind` decides
which answers.

The four sites that reach it are the annotation resolver (`types/mod.rs`), the
metadata type-ref lowerer (`type_ref.rs`), the `use` directive
(`synthesis/mod.rs`), and the generic template's id remap
(`generic_template.rs`).

A struct carries one thing an enum does not: **the default a field falls back
to** when a literal omits it. That is source, evaluated at the literal's site,
so the layout entry holds an `axle_ast::expression::Expression` and
`synthesize_struct` re-materialises one from the constant the blob carried.

Without it a stdlib option record would have to be written out in full at every
call site — E0743 on exactly the fields the author meant to leave alone — which
is the whole reason the record exists.

The default crosses as one of four literal shapes (`ConstDefault`: int, float,
bool, text) and not as an expression. An expression would need its whole
environment to come with it: the names it reads, the functions it calls, the
module they live in. A stdlib struct whose default is not a literal is refused
where it is declared, at build time, rather than exported half-way.

### The layout freeze applies to a struct too

`HirProgram::stdlib_classes` is named for classes and means *every type
synthesised from the metadata whose arrangement is already frozen in
`stdlib.bc`*. `field_layout` reads it to leave those types laid out as
declared.

A struct is where that matters most, because a struct crosses **by value**.

The stdlib unit compiled `HttpClient.get(url, opts)` against the arrangement its
own build chose (`is_stdlib_build` — no permutation at all), and a user unit
that packed the same record would hand that callee its fields in an order the
callee never agreed to: the argument arrives with a string where an `i32` is
read.

Nothing goes red until the load. `synthesize_struct` therefore records the type
in `stdlib_classes`, and the two halves — the producer's `is_stdlib_build` and
the consumer's `stdlib_classes` — are both required.

Guards: `tests/samples/compile_pass/net/http_request_options.axle` and
`http_request_options_deadline.axle` pass a stdlib struct by value across the
boundary; without the freeze the first argument load faults.

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| Handle class whose whole instance surface is Axle façades | reads as a regular class (no `extern "C" fn` to key the verdict on) | a flag on `HirClassExport` written by the stdlib build from the Rust `_new` shim |
| Stdlib trait default body beyond the self-referential primitive shape | not grafted cross-crate: `default_body_graftable` admits only the primitive shape the build carries | a shared id remapper for the carried body (`hir_builder/type_def/trait_default.rs`, module `//!`) |

## See also

- [`type-resolution.md`](type-resolution.md) — IdTable + ScopeEnv (main path)
- [`lower-ctx.md`](lower-ctx.md) — `GenericsCtx` and `SynthesisGuards`, the state these synthesisers read and write
- [`stdlib-generic-monomorphisation.md`](stdlib-generic-monomorphisation.md) — the full-body generic classes that instantiation clones
- [`../analyses/effects.md`](../analyses/effects.md) — why a handle class's constructor may not declare an error set
- [`axle_stdlib` README](/crates/5-stdlib/axle_stdlib/README.md) — FFI mangling and `prelude.toml`
- [`axle_hir` README](/crates/0-base/axle_hir/README.md) — `HirType::User` and `HirTypeDef::Class`
