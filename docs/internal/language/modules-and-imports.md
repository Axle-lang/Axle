# Modules and imports — `use`, paths, re-exports

What a `use` line names, how a path is checked against the library it points
into, and how a crate hands a name on to its own dependents.

**What it is.** The rules for `use`, the statement that binds a name in a file.

**Why it matters.** A wrong path is caught at the `use` line with a diagnostic
that names the fix, not several lines later at a call site.

**How to use it.** Import a symbol for a short call site, a module for a busy
import block, and use `pub use` only for names a dependent should reach through
your crate.

| Question | File | Entry point |
|---|---|---|
| The grammar of a `use` | `crates/1-frontend/axle_parser/src/declarations/use_decl.rs` | `parse_use`, `parse_use_item` |
| Module or symbol? | `crates/2-sema/axle_sema_lowering/src/hir_builder/pre_passes/use_tree.rs` | `classify_use_bindings` |
| Is the `std` path right | `crates/0-base/axle_hir_exports/src/lookup/queries.rs` | `resolve_import` |
| Short spellings | `crates/0-base/axle_hir_exports/src/lookup/module_paths.rs` | `canonical_module_path` |
| Re-exports | `crates/2-sema/axle_sema_lowering/src/lowering/exports.rs` | `record_reexports` |
| What needs no `use` | `crates/5-stdlib/axle_stdlib/axle/prelude.toml` | the three tables |

What a `use` leaf goes through:

```text
use a::b::Leaf;
   │
   ├─ `__` name ───────────────────────► refused as reserved
   ├─ path is a module or a prefix ────► namespace alias
   └─ otherwise a symbol
         ├─ root `std` ──► resolve_import ──► E0756 if no module under the path exports it
         ├─ dependency ──► export table  ──► E0036 / E0028
         └─ `crate::` or bare ──► no check here; a call naming nothing is E0002
```

## The shape of a `use`

```axle
use std::collections::HashMap;              // one symbol
use std::io::{FileInputStream, FileOutputStream};   // several from one module
use std::numeric::math as m;                // a module, under a chosen name
use crate::config::SCREEN_W;                // a symbol of this crate
use mathx::triple;                          // a symbol of a dependency
```

A `use` binds a **name in the importing file**. It never declares anything and
never moves code: the item stays where it was declared, and the import is the
local spelling that reaches it.

**Every statement ends with `;`**, and `as` renames whatever the leaf bound — a
symbol or a module alike. There is no glob form: a `use` names what it brings
in.

**Inside a brace group an item takes one `::`** followed by a name or a further group.

| Written | Verdict |
|---|---|
| `use std::text::{regex::Pattern, StringBuilder};` | accepted |
| `use std::{io::{path::{Path}}};` | accepted: each step opens its own group |
| `use std::{io::path::Path};` | parse error: a `::` chain inside a group; hoist the outer segments into the prefix |

### A leaf is either a module or a symbol

The syntax does not distinguish them — `use std::io;` and `use std::io::File;`
differ only in whether the last segment happens to be a module — so the library's
own module list decides. A leaf whose joined path **is** a module, or is a
strict prefix of one, binds that namespace; anything else is a symbol.

```axle
use std::numeric::math;      // an exact module → members written `math::name`
use std::sys;                // a prefix of std/sys/… → the whole group

fn main() : i32 {
    let h : f64 = math::hypot(3.0, 4.0);   // qualified through the alias
    return 0;
}
```

The two forms coexist deliberately: the symbol form keeps a call site short,
and the module form keeps a busy file's import block to one line.

## A path names a module, and is checked against it

For a `std`-rooted path, the symbol must be exported by the module the path
names **exactly**, or by any module **below** it.

*Below* is what makes a short path a feature rather than an accident:

```axle
use std::ffi::libc::libc_malloc;  // names the group; the symbol is in std/ffi/libc/mem
use std::collections::HashMap;    // names the group; the class is in std/collections/hashmap
```

and *exact-or-below together* are what make a wrong path an error:

```axle
use std::io::libc_malloc;         // E0756 — `std::io` does not export `libc_malloc`
use std::totally::bogus::thing;   // E0756 — No module exports `thing`
```

The two spellings of [E0756](../errors/codes/types-and-members.md#stdlib-import-paths-e0756) say
which of the two mistakes it is. When the symbol exists somewhere else, the message names its real
home — the name was right and the path was not, so re-checking the spelling would be the wrong
advice.

When nothing declares the name anywhere, nothing can be suggested, and the message says so instead
of pointing at a module.

**Exact wins over below**, so a symbol declared in an umbrella module is never
shadowed by a same-named one in a child.

**And the module you name is the declaration you get.** Two modules may declare
the same name; a search of the library answers with whichever module comes
first, so the path is what tells them apart:

```axle
use std::io::InputStream;             // the byte-stream trait
use std::io::path::Path;              // the class, from a child module
```

The selection happens where the declaration is materialised, from the same
written path the check above reads. Keeping the leaf name alone does not fail at
the `use`: it binds the other declaration, and the program fails several lines
later on an argument count that is right for the type it never asked for.

The module form goes through the same check: a leaf that matches no module and
no module prefix is classified as a symbol, so `use std::nowhere;` asks whether
anything under `std` exports `nowhere` and reports E0756 when nothing does.

**Only `std` is checked here.** A dependency alias is answered where it is
understood, against that crate's export table (E0036 / E0028). A build carrying
no library metadata at all checks nothing: there is no library for a symbol to
be absent from.

A `crate::`-rooted or bare path is checked at **neither** end of the `use` — there is no project
resolver doing it.

What such an import binds is settled by use: a single-crate build concatenates its modules, so the
leaf either names a real declaration or names nothing, and calling a name that names nothing is
**E0002** at the call.

There is no deferred link-time resolution to fall back on: treating the binding as one makes
`axle check` report success and `axle build` fail on a target codegen cannot lower. An *unused*
import of a name that exists nowhere is still silent.

**A class member imported as a free function is let through on purpose.**
`use std::collections::add;` names a real module and a real name — `add` is a
method of `ArrayList` — so a path error would send the author looking for a
module that is already correct. The call site words it better, and is where the
diagnostic lands: **E0002**, naming the owning class and the `list.add(x)` form.

### Short stdlib spellings

The on-disk layout files modules thematically (`std/numeric/math`), and the surface accepts the flat
spelling too (`std::math`).

The alias is **derived** from the module list, not tabulated: a written `std/<stem>` resolves to the
one module under `std/` whose last segment is `<stem>` — and only when there is exactly one, so a
new module needs no entry anywhere and an ambiguous stem stays unresolved rather than picking a
side.

| Short spelling | Canonical module |
|---|---|
| `std::math` | `std/numeric/math` |
| `std::random` | `std/numeric/random` |
| `std::regex` | `std/text/regex` |
| `std::path` | `std/io/path` |
| `std::util` | `std/core/util` |
| `std::process` | `std/sys/process` |

Mangling keys on the module **stem**, so the short spelling never changes a
symbol's linked name.

```axle
use std::math;               // the same module as `use std::numeric::math;`

fn main() : i32 {
    let r : f64 = math::hypot(3.0, 4.0);
    return 0;
}
```

## `pub use` — re-exporting

`pub` on a `use` makes the imported name part of **this crate's** offer to its
own dependents. A re-export is not a declaration; it is a statement that a
dependent may reach that item through this crate without knowing where it was
declared.

```axle
// corex/src/lib.axle — declares the item
pub fn quadruple(x : i32) : i32 { return x * 4; }

// facade/src/lib.axle — declares nothing of its own
pub use corex::quadruple;

// app/src/main.axle — reaches it through the façade
use facade::quadruple;
fn main() : i32 { return quadruple(6); }
```

**The alias is what is exported**, not the original: `pub use corex::add as plus;` hands on `plus`, because that is the name this crate offers and a
dependent that has never heard of `corex` should not have to guess the other one.

A bare `use` is left alone — it brings a name into this file's scope and says
nothing about what the crate hands on, which is the whole distinction `pub`
draws here.

**Every kind of item the export table carries is handed on**, because a re-export is not a second
mechanism: what a crate publishes is one table, and the name a dependent resolves is the same name
whether the crate declared it or imported it.

So a re-exported **function**, **type** and top-level **constant** all cross the boundary, and a
re-exported class carries its `pub static` fields with it exactly as a direct import does
(`Flags::RESIZABLE` works through the façade). A `pub use` of a global binds the declaring crate's
own slot.

A **module** is the one leaf that exports nothing: the table is keyed by bare
name and has no namespace, so `pub use crate::math;` re-exports no member.

## A path may resolve to a per-backend file

A `crate`-rooted path names a module of the project, and which *file* that module is may depend on
the target.

A crate that declares a [port](../overview/ports.md) in its `axle.toml` puts that backend's code in
the port's directories, and `crate::platform::sys_clock` resolves to the file `sys_clock.axle` under
the crate's `platform` directory, or to the same file under the active port's directory there
(`<dir>/sys_clock.axle`).

The importing file never changes:

```axle
use crate::platform::sys_clock::SysClock;   // portable, and reads as portable
```

That invariance is the whole point — if the path carried the backend, every
portable caller of a seam would name one. Nothing is reserved: a crate with no
`[port]` table has no port directories, so a `probes/linux/` is an ordinary
directory. Two implementations of one path, or none for the target being built,
are refused rather than resolved by precedence.

## What needs no `use` at all

A small **prelude** is auto-visible in every file:

- the **print vocabulary** — `print`, `println`, `eprint`, `eprintln` are bare
  words, not members of anything;
- the **exception hierarchy**, so a `! IOException` set resolves with no import,
  along with `Object` and `String`;
- the **class-form facades** — `Console`, whose `Console::println(…)` reaches
  the same dispatch as the bare word; `Random` (a shared PRNG);
  `ProcessBuilder` / `Process` (a pid and live stdio handles); and
  `Float` / `Char`;
- a handful of **process and clock free functions** whose signatures are
  primitive-typed: `exit`, `sleep`, `now`, `nanoTime`, `argc`, `pid`,
  `parentPid`, `hasEnv`.

Everything else is library and needs an import: collections, I/O streams, net,
regex, time, the concurrency primitives. The prelude is the language's
vocabulary, not the library's index.

**A prelude free-function name cannot be redeclared at the top level.** The names of
`[free_functions]` in `prelude.toml` (`exit`, `sleep`, `now`, `pid`, …) are refused with **E0003**
(`prelude_name_reserved`) wherever a `fn` declares them, at the top level or nested in a body,
because a bare call to that word would never reach the declaration.

A method of a class may carry the same name, since a call written `x.exit()` names its receiver.

The bare builtins `print` / `println` / `eprint` / `eprintln` are not in that list: a top-level
`fn println(x : i32)` is accepted and outranks the builtin for every bare call
(`tests/samples/compile_pass/functions/user_function_shadows_a_prelude_builtin.axle`).

The reserved `__`-prefixed spellings are refused as well: user code naming one gets a diagnostic
that calls it reserved.

Intrinsic names are reserved the same way: `getUnchecked`, `setUnchecked`, the word-access names and
the SIMD literal constructors (`f32x8`) are refused as E0003 (`reserved_intrinsic_name`).

Methods on primitive values (`x.sqrt()`, `n.abs()`, `s.toI32()`) need no import
either — they are part of the type's surface. See
[`types.md`](types.md#methods-on-primitive-values).

## Diagnostics at a glance

| Form | Meaning | Diagnostic | Sample (under `tests/samples/compile_fail/`) |
|---|---|---|---|
| `use std::io::libc_malloc;` | the symbol is under no such path | E0756 (`import_not_under_path`) | `import_errors/import_from_the_wrong_module.axle` |
| `use std::nowhere;` | no module or symbol exists under that name | E0756 (`import_names_nothing`) | `import_errors/import_of_a_symbol_that_does_not_exist.axle`, `import_errors/import_of_a_module_that_does_not_exist.axle` |
| `use std::collections::add;` then `add(x)` | a class method imported as a free function | E0002 (`imported_name_is_method`) | `import_errors/bare_import_of_static_method.axle` |
| `fn exit(code : i32)` at top level | a `[free_functions]` prelude name cannot be redeclared | E0003 (`prelude_name_reserved`) | none; the check is `reject_reserved_fn_name` |
| `use std::{io::path::Path};` | a `::` chain inside a brace group | parse error | none |
| `use std.io::println;` | segments are separated by `::`, not `.` | parse error | none |
| `use facade::name;` with no `pub use` in `facade` | the dependency does not export it | E0036 / E0028 | none; unit test `test_workspace_non_pub_item_is_rejected` in `crates/2-sema/axle_sema/tests/pipeline/workspace.rs` |

## See also

- [`../language.md`](../language.md) — the language spec index
- [`interop-and-crates.md`](interop-and-crates.md) — crates, workspaces, `axle.toml`
- [`declarations.md`](declarations.md#top-level-constants) — top-level constants, the idiomatic shared tunable
- [`types.md`](types.md) — Types
- [`../errors/codes/types-and-members.md`](../errors/codes/types-and-members.md) — E0756, E0028, E0036
- [`../sema/pipeline/pre-passes.md`](../sema/pipeline/pre-passes.md) — where a `use` is classified and checked

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| Glob import (`use std::*;`) | Not in the grammar: a `use` names what it brings in, and `*` is a parse error. | `parse_use_item` in `crates/1-frontend/axle_parser/src/declarations/use_decl.rs`. |
| A `::` chain inside a brace group (`{io::path::Path}`) | Refused by the parser, which asks for the outer segments to be hoisted. | `parse_use_item` in the same file. |
| Unused import of a name that exists nowhere | Silent for a `crate::`-rooted or bare path: only a use reaches a check. | A `crate::`-rooted check beside `register_refusals::stdlib_path_holds`. |
| Re-exporting a module namespace (`pub use crate::math;`) | Re-exports no member: the export table is keyed by bare name. | A namespace key in `CrateExports`, filled by `record_reexports` in `crates/2-sema/axle_sema_lowering/src/lowering/exports.rs`. |
