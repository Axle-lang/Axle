# C interop, crates, and workspaces

**What.** The contract at the C boundary (`extern "C"`, `@link`, `ptr<T>`, `unsafe`), and how `axle.toml` packages a crate and resolves dependencies.

**Why.** A boundary that guesses a convention or a layout fails silently at run time, so each form states its ABI and its layout explicitly. **How to read it.** C interop first, crates and workspaces after.

| Question | File | Entry point |
|---|---|---|
| The `extern "C"` marker and blocks | `crates/1-frontend/axle_parser/src/declarations/extern_marker.rs` | `parse_extern_marker`, `parse_extern_block` |
| Layout and export checks | `crates/2-sema/axle_sema_passes/src/hir_checks/ffi/` | `extern_layout.rs` |
| Where libraries to link come from | `crates/2-sema/axle_sema_lowering/src/hir_builder/pre_passes/` | `link_libs.rs` |
| The crate graph | `crates/6-tools/axle_project/src/workspace/builder.rs` | `load_workspace` |
| Manifest fields | `crates/6-tools/axle_project/src/manifest.rs` | `crate_kind`, `dependency_root` |

## C interop

`extern "<abi>"` is the one marker for the C boundary. One rule to learn —
*this side belongs to that ABI* — applied in each position it can be
written:

| Position | Form | Meaning |
|---|---|---|
| `fn`, no body | `extern "C" fn abs(v : i32) : i32;` | **import** a foreign symbol |
| `struct` / `class` | `extern "C" struct MSG { … }` | the record's layout is that ABI's |
| `fn`, with a body | `extern "C" fn f(a : i32) : i32 { … }` | **export** a symbol under that ABI |
| type position | `extern "C" (ptr, u32) => i64` | a **thin** function pointer — one machine word |
| block | `extern "C" from "user32" { fn …; }` | a group of imports, and where they come from |

```axle
extern "C" fn abs(v : i32) : i32;          // symbol: "abs"

@link(symbol = "strlen")
extern "C" fn libc_strlen(s : ptr<i8>) : i64;   // symbol: "strlen"
```

**The symbol is the name as written.** `@link(symbol = …)` pins the foreign
symbol only when it differs from the Axle-side name — writing it when the
two coincide repeats the name for nothing.

**A symbol the runtime declares has one signature.** `malloc`, `free`, `memcpy`, the `axle_*`
primitives — every symbol with a row in `abi::runtime_fn` — are declared by codegen from that row,
so a binding to one — or an export that defines one — must agree with it: same arity, and every
parameter and the return of the machine shape the row names.

A binding that contradicts it is **E0764** at the declaration
(`hir_checks::ffi::catalogued_import`).

The check judges only a type whose shape is certain (the catalogue's integer and float widths, a
pointer or dynamic array, `bool`, `void`) and stays silent on the rest, where codegen's own
comparison remains the net.

**One uncatalogued symbol, one binding per crate** (**E0778**):

- **Rule:** a symbol the runtime catalogue does not declare takes one top-level
  `extern "C" fn` binding per crate. The second is refused at its declaration, carrying
  the position of the first
  (`hir_builder::pre_passes::native_symbol_collision`).
- **Why:** codegen shares one declaration between bindings that marshal alike
  and leaves a differing twin under a suffixed name (`@strlen.1`) that no object
  provides; pass 1 cannot tell which pairs marshal alike, so every second
  binding is refused.
- **Exempt:** catalogued symbols (`E0764` judges a divergence) and the stdlib,
  whose overloads share a mangled stem by construction.
- **Detail:** [`errors/codes/types-and-members.md`](../errors/codes/types-and-members.md#e0778--one-c-symbol-one-binding).

**The ABI string is required.** A bare `extern` would have to default to
one convention, and the boundary is where a silently-defaulted guess
cannot be recovered from: the caller passes arguments one way, the callee
reads them another, and no diagnostic anywhere reports it. `"C"` is the
one implemented; any other spelling is refused at the declaration,
where the reader can see it.

An `extern "C"` **record** is a layout the compiler is told not to improve.

`hir_analyses::layout::field_layout` packs an ordinary type by descending alignment — invisible to
Axle, since every access is translated through the same table, and *not* invisible to C, which
computes offsets from the declaration.

The marker is what excludes the type from that packing, and from having a child folded into it
(`field_inline`). See [`sema/analyses/object-layout.md`](../sema/analyses/object-layout.md).

An `extern "C"` record can be measured, which is what lets a declaration
replace a hand-written offset table:

```axle
extern "C" struct MSG {
    hwnd : ptr; message : u32; wParam : u64; lParam : i64;
}

@layout(packed)
extern "C" struct BmpHeader { magic : u16; size : u32; }   // 6 bytes, not 8

wc.cbSize = sizeof<WNDCLASSEXW>() as i32;
let at = base + offsetof(MSG, message);
```

`@layout(packed)` refuses the padding as well as the reordering; on a record with no marker it is
**E0751** (nothing outside the program is reading those bytes).

`sizeof<T>()` accepts the scalars, `ptr`, a static array of those, and a record that declared its
layout; `offsetof(T, f)` accepts only the last.

Anything else is **E0752** — an ordinary record is arranged for density by a heuristic the compiler
is free to improve, so its size is a decision rather than a number a program may write into a file.

### Exporting

The same marker with a **body** goes the other way: this program defines
the symbol, and something outside it calls in.

```axle
extern "C" struct Vec3 { x : f64; y : f64; z : f64; }

extern "C" fn axle_dot(a : ptr<Vec3>, b : ptr<Vec3>) : f64 { … }
```

```console
$ axle build lib.axle --emit=object -o lib.o
$ axle build lib.axle --emit=header -o lib.h
$ cc main.c lib.o -laxle_runtime
```

Which direction the marker means is read off the presence of a body, at the parser — the only place
that can see it — and travels as one `ExternLink::{Import, Export}` so a declaration cannot be an
import under one reading and an export under another.

An export keeps external linkage and is exempt from the post-link internalisation every other
function undergoes; `--emit=object` also stops requiring `fn main`, because an object file is linked
into someone else's program and *that* program brings the entry point.

An exported signature must be one the other side can build and read:
**E0753** otherwise. Two cases:

- a type with no C representation — a `string`, a class, a `Shared<T>`;
- a **record by value**. That one *is* representable and is still refused:
  Axle hands a record to a function through a pointer to the caller's
  storage, while the C ABI classifies its fields into registers. The
  callee would read the wrong bytes and report nothing, so the fix is a
  `ptr<T>` parameter.

`--emit=header` writes the `.h`: the exported functions and the `extern "C"` records their signatures reach, in dependency order. It writes **no
offsets and no sizes** — those are the consumer's compiler's to compute
from the declaration, which is the whole point of `extern "C"` on the
record, and a second answer would be wrong the first time the two
disagreed.

### Grouping imports

```axle
extern "C" from "user32" {
    fn RegisterClassExW(wc : ptr) : i32;
    fn CreateWindowExW(style : i32) : ptr;
}
```

Expands to exactly the declarations the long form produces — the same AST node, under the block's
ABI, each member parsing its own annotations — plus the one thing the long form cannot say: which
library the symbols come from.

Each member records it in `FunctionDecl::extern_from` (`ExternBlockOrigin`: the library, how many of
the member's leading annotations the block wrote, and the block's own span), and that is the
library's only carrier for linking: a block with no member imports nothing and links nothing.

Such a block is still listed on `Program::empty_extern_blocks`, which sema never reads — it exists
so the formatter does not delete a block the author wrote.

The count is what lets the formatter print the block's annotations on the block head, and the span
is what groups exactly the members of one block.

The parser reads a declaration's annotations once, ahead of deciding whether
a block follows (`Parser::parse_top_level_item`), and hands them to the block
parser or the ordinary declaration parser — one reading of the annotation
grammar for both.

Annotations written on the block are written on every member, ahead of the member's own
(`parse_extern_block`), and **`@target` is the only one a block admits**.

A selection said of every member is what a block means; a binding — `@link(symbol = …)`, or any
other annotation — names one declaration and would silently name them all, so on a block it is
E0012.

(`@wait`, which the stdlib alone may write, is refused on a block the same way; in a program it is
not a known name at all, E0011.) The block layer is held to a site of its own (`Site::ExternBlock`)
and the member's own annotations to the member's site, so the two layers are checked apart.

`@target` on the block therefore selects the block: `target_filter` drops every member for another
target. A member's own `@target` narrows the block's — `Selection::holds` requires every `@target` a
declaration carries — and, being on a different layer, is not the same annotation written twice.

Both `target_filter` and `annotation_check` report a malformed block annotation once, not once per
member it was copied onto (`SemanticError::drop_repeats`: the same span and message is one finding).

The link line is derived once, from what survives that selection:

```text
filtered programs ──► link_libs::named_by ──► HirProgram::link_libs
   (extern_from.lib)    first seen first,          │  set_link_libs, after
                        each library once          │  the pass schedule
                                                   ▼
                       driver: spend_program_link_libs + [link] + --link-lib
```

`hir_builder::pre_passes::link_libs::named_by` reads the `extern_from.lib` of the filtered programs
— first occurrence first, each library once — and the `axle_sema` entry point publishes it as
`HirProgram::link_libs` (`with_link_libs` in `crates/2-sema/axle_sema/src/api.rs`, through the
field's one write door `HirProgram::set_link_libs`, after the pass schedule, so no pass sees a
half-written list).

A library whose every declaration the target dropped is therefore absent. The driver reads that
field and derives nothing (`PipelineOptions::spend_program_link_libs`), beside whatever
`axle.toml`'s `[link]` and `--link-lib` already asked for.

The library is the **crate's**, and it travels with it: a dependency whose block names `gdi32` links
`gdi32` into whatever binary uses that dependency, without the consumer's manifest repeating it.

Every build path spends it — both single-crate entry points in `pipeline::emit`
(`compile_to_binary_with_opts` for one source, `compile_emit_unit` for a resolved unit) and the
workspace one in `pipeline::workspace`, whose one `HirProgram` was lowered from every member and so
lists every member's — because the artefact is one binary and the linker is asked once.

A path that lowers the block and does not append `HirProgram::link_libs` to the linker's options
loses the answer silently: the only symptom is an `undefined symbol` at link time, with no
dependency edge needed to reach it.

### Callbacks

An Axle function value is the fat `{ code, env }` pair, which is what lets a
capturing lambda and a bare function share one indirect-call shape. A C
caller stores one word and passes no environment, so the two are different
representations, not one convention over one type — and `extern "C" (…) => R` is the second one:

```axle
extern "C" fn qsort(base : ptr, n : i64, size : i64,
                    cmp : extern "C" (ptr, ptr) => i32) : void;

fn cmpI32(a : ptr, b : ptr) : i32 { … }

qsort((&xs[0]) as ptr, 4, 4, cmpI32);      // degrades at the argument
```

```text
  Axle function value (fat, 2 words)          C function pointer (thin, 1 word)
  ┌──────────────┬──────────────┐             ┌──────────────┐
  │ code         │ env          │             │ code address │
  └──────┬───────┴──────┬───────┘             └──────┬───────┘
         │              │ null for a                 │
         │              │ non-capturing fn           │
         ▼              ▼                            ▼
   called with the declared parameters,       called with exactly the declared
   plus env as a trailing argument            parameters, nothing trailing
```

Degrading is a retyping, not a conversion: the node keeps its identity and codegen emits the shape its type asks for.

A named `fn` **degrades** to the thin shape where a thin one is expected —
at an argument, at a variable's declared type, or at a field store. Nothing is converted: the
address was always there, and the fat pair is what codegen would otherwise
have built around it. A lambda that captures nothing degrades too (sema
hoists it to a top-level function first).

Two things make one word impossible, and each is its own **E0748** message because each has a
different fix: the function **captures**, or it **can throw** (the unwind would cross a frame the
foreign caller owns).

A value that merely *holds* a function — a binding, a field — is refused too: what is handed over is
a function's own address, so it has to be one this program declares. That refusal is also **E0748**,
worded for a value that names no function.

A thin slot can also be left with **no** function. The bare `null` literal
takes the thin type directly, "no function" being the zero word — the one
value that reaches a one-word slot without naming a function, and therefore
without `unsafe`. A field, parameter or local of function type may be
initialised to `null`, assigned `null` to clear it, and compared against
`null` to ask whether one is set:

```axle
struct Dispatch { pCreateBuffer : extern "C" (i64, ptr, ptr, ptr) => i32; }

var table = Dispatch { pCreateBuffer: null };
if (table.pCreateBuffer == null) { … }
table.pCreateBuffer = createBuffer;        // a named fn degrades, as above
```

This is the shape a C dispatch table needs — a record of callbacks a loader
fills in later, where an entry may stay unset. The `unsafe` is owed only by
the `ptr` ↔ thin-fn cast, where a loader's address *is* made callable;
leaving a typed slot empty claims no such thing.

The other direction is a cast, because nothing about it can be checked:

```axle
unsafe {
    let addr : ptr = GetProcAddress(m, name);
    let draw : extern "C" (u32, i32, i32) => void =
        addr as extern "C" (u32, i32, i32) => void;
    draw(GL_TRIANGLES, 0, 36);
}
```

`f as ptr` goes the same way, for carrying a callback around before handing
it over. Both are **E0707** outside `unsafe` — the address may be null, may
have another signature, may not point at code at all.

`ptr<T>` is the FFI bridge and is **unchecked**.

Four operations are only allowed inside an `unsafe { … }` block, each **E0707** otherwise:
taking an address with `&`, dereferencing it or a `ptr<T>`, casting `i64 ↔ ptr<T>`, and casting
between a `ptr` and a thin C function pointer in either direction (`f as ptr` above, and the
`addr as extern "C" (…) => …` beside it).

The two bounds-guard-skipping intrinsics carry the sibling gate (**E0708**). The gate is on those
operations and **not on the call**: a direct call to a top-level `extern "C" fn` — libc's `getpid()`
from safe code — and a call through a function-pointer *value* both compile without `unsafe`.

ABI names come from `axle_common::abi`.

## Crates & workspaces

A **crate** is one `axle.toml` package. It builds to a binary (`bin` —
has `main`, the default) or a library (`lib` — exports `pub` items, entry
`src/lib.axle`). The kind is `[package] kind = "bin"|"lib"` (inferred from
whether `src/main.axle` or `src/lib.axle` exists when omitted).

A crate in the graph has **one** entry, hence one kind — chosen by its role in the build
(`workspace::builder::Reach`). A build links one program, the root's: the root is read from
`Manifest::own_root`, so a crate holding both `src/main.axle` and `src/lib.axle` infers `bin` and
builds its program.

Every other crate — a dependency or a workspace member alike — is a library to that program and is
read from `Manifest::dependency_root`: its `src/lib.axle` when it has one, so a dependent sees what
the library root reaches and re-exports, never another program's `main`.

An explicit `[package] entry` or `kind` overrules the `lib.axle` preference: the manifest is the author's answer.

Rooted at `main.axle`, it would hide every item its program happens not to call — a scalar oracle, a
test helper — behind an `E0036` far from its cause.

Deciding by role rather than by the first edge that reaches the crate keeps the answer independent
of the order `[members]` lists the crates in; the one crate still read through its own root by a
dependent is the root itself, when something depends on it.

```toml
# app/axle.toml
[package]
name = "app"

[dependencies]
mathx = { path = "../mathx" }   # a path dependency on a sibling lib crate
```

**What a build checks.** A build of a program checks the crate being built
whole, and of each dependency what the program or that crate reaches. A
dependency function nothing reaches is not compiled, so an error in it is
reported by a build of the dependency itself, or by `axle check`.
(`docs/internal/sema/transforms/reach.md`.)

A crate's `pub` top-level items are visible to crates that depend on it;
everything else is crate-private. A dependent reaches them Rust-style —
either bring a name into scope with `use`, or call it by its qualified
path:

```axle
// mathx/src/lib.axle
pub fn triple(x : i32) : i32 {
    return x * 3;
}
// crate-private
fn helper() : i32 {
    return 9;
}

// app/src/main.axle
use mathx::triple;
fn main() : i32 {
    let a : i32 = triple(7);             // via `use`
    let b : i32 = mathx::triple(7);      // qualified, no `use`
    return a + b;
}
```

Each crate keeps its **own namespace**: two crates may each declare a
bare `add` / `Point` without colliding — a dependent disambiguates by the
crate it imports from. Diagnostics: **E0036** when a dependency has no
such item, **E0028** when the item exists but isn't `pub`.

### Re-exporting with `pub use`

`pub` on a `use` makes the imported name part of this crate's own offer. A
crate can therefore hand on an item it does not declare — a façade crate whose
whole export surface is re-exports is a valid library:

```axle
// facade/src/lib.axle
pub use corex::quadruple;
```

A dependent then writes `use facade::quadruple;` and never names `corex`. The **alias** is what is
exported (`pub use corex::add as plus;` offers `plus`), and a bare `use` exports nothing — it only
brings a name into this file's scope.

Every kind of item crosses the boundary — a function, a type with its `pub static` fields, a
top-level constant — while a module leaf exports nothing. Full rules:
[`modules-and-imports.md`](modules-and-imports.md#pub-use--re-exporting).

`[workspace] members = ["app", "mathx"]` in a root manifest ties a set of member crates into one
build.

`axle build <dir>` compiles the whole crate graph (dependency-first, cycles rejected) into one
binary; each dependency crate's symbols are mangled (`__axle_crate_<crate>_<item>`) so nothing
clashes at link, while the entry bin's `main` stays `main`.

Scaffold with `axle new <name>` (bin), `axle new <name> --lib` (lib) or `axle new <name> --workspace` (a binary root beside a `core` library).

## See also

- [`../language.md`](../language.md) — the language spec index
- [`declarations.md`](declarations.md) — Declarations
- [`modules-and-imports.md`](modules-and-imports.md) — `use`, module aliases, re-exports
- [`types.md`](types.md) — Types
- [`classes-and-structs.md`](classes-and-structs.md) — Classes and structs
- [`traits-and-generics.md`](traits-and-generics.md) — Traits, `match type`, and `@derive`

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| Captures in a C callback | Refused by design (**E0748**). A thin pointer has no environment, so a callback that needs state reaches it through a global, since the caller passes no environment. | `adopt_thin_fn_type` and `refusal` in `crates/2-sema/axle_sema_lowering/src/hir_builder/expr/thin_fn.rs`. |
| Throwing callback | Refused by design (**E0748**). | The same refusal function. |
| Record passed by value across an export | Refused by design (**E0753**). Take a `ptr<T>` parameter. | `check_export_signature` in `crates/2-sema/axle_sema_passes/src/hir_checks/ffi/extern_layout.rs`. |
| Trait default body of a dependency crate | Grafted onto a declarer in the dependent crate when the body names only literals, `self`, its parameters and the members reached through them; any other body, and a generic trait, is refused with **E0026** at the declarer. | `crates/2-sema/axle_sema_lowering/src/hir_builder/type_def/trait_default_carry.rs`. |

`Selection::holds` in `crates/2-sema/axle_sema_lowering/src/hir_builder/pre_passes/target_filter.rs`
is where a member's own `@target` narrows the block's: it requires every `@target`
a declaration carries to select the target.

## Diagnostics at a glance

| Form | Meaning | Diagnostic | Sample (under `tests/samples/`) |
|---|---|---|---|
| `extern "C" fn` binding a runtime symbol with another arity or width | the catalogue's one signature | E0764 | `compile_fail/ffi/catalogued_binding_arity.axle`, `compile_fail/ffi/catalogued_binding_return.axle` |
| a second binding of one uncatalogued C symbol in one crate | one binding per symbol | E0778 | `compile_fail/ffi/duplicate_native_symbol.axle` |
| a field of an `extern "C"` record the other side cannot declare | no C shape | E0749 | `compile_fail/ffi/extern_record_bounded_field.axle` |
| an `extern "C" class` that something inherits from | the subclass word shifts every field | E0750 | `compile_fail/structs/extern_class_inherited.axle` |
| `extern "Rust"` or a bare `extern` | unknown or missing ABI | parse error | `compile_fail/ffi/extern_unknown_abi.axle`, `compile_fail/ffi/extern_without_abi_string.axle` |
| `@layout(packed)` on a record that is not `extern "C"` | padding is not observable | E0751 | `compile_fail/structs/packed_without_extern.axle` |
| `sizeof` / `offsetof` on an ordinary record | layout is not promised | E0752 | `compile_fail/structs/sizeof_unpromised_layout.axle` |
| an exported signature with a string, a class, or a record by value | no C representation | E0753 | `compile_fail/ffi/export_record_by_value.axle`, `compile_fail/ffi/export_signature_not_c.axle` |
| a lambda or a throwing function as a C function pointer | one word cannot carry it | E0748 | `compile_fail/ffi/c_function_pointer_lambda.axle`, `compile_fail/ffi/c_function_pointer_throws.axle`, `compile_fail/ffi/c_function_pointer_not_a_named_fn.axle` |
| a `ptr` cast to or from a thin function pointer outside `unsafe` | the address is unchecked | E0707 | `compile_fail/ffi/c_function_pointer_cast_outside_unsafe.axle` |
| an annotation other than `@target` on an `extern "C" from` block | a binding names one member | E0012 | `compile_fail/annotations/link_on_an_extern_block.axle` |
