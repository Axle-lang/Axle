# Imports — `use path::X` reference

> **Status: COMPLETED.** The migration from `import { X } from "…";` to
> Rust-style `use a::b::X;` is fully landed. The legacy `import` token
> stays reserved and surfaces a rewrite hint via `ERR_IMPORT_RETIRED`.
>
> Document trimmed to the grammar reference + design constraints —
> the original 6-phase migration plan lives in the git log.

## Grammar (current)

```
use_decl      ::= "use" use_path ";"

use_path      ::= path_segment ("::" path_segment)* use_tail?

path_segment  ::= IDENT                              // "std", "io", "Vec"

use_tail      ::= "::" use_tree
                | "as" IDENT                         // alias au niveau feuille
                | (nothing)                          // import du module entier

use_tree      ::= "{" use_item ("," use_item)* ","? "}"   // groupe
                | IDENT ("as" IDENT)?                     // simple item

use_item      ::= IDENT ("as" IDENT)?
                | IDENT "::" use_tree                    // nested group
```

## Examples

Valid:

```axle
use std::io;                                              // module seul
use std::io::println;                                     // leaf
use std::io::println as log;                              // leaf + alias
use std::io::{println, eprintln};                         // groupe
use std::io::{println, eprintln as err};                  // groupe + alias sur un item
use std::{io, system};                                    // modules multiples
use std::{io::println, system::sleep};                    // leafs multiples nested
use std::{io::{println, eprintln}, system::{sleep, now}}; // imbrication profonde
```

Invalid (diagnostic expected):

```axle
use std.io::println;           // syntax: `.` instead of `::`
use "std/io"::println;         // syntax: string literal forbidden
use std::io::{};               // syntax: empty group
use std::io::println::foo;     // sema: println is not a module
use std::garbage::something;   // sema E0021: unknown module
```

## Design constraints (still apply)

- **No `super::`, `self::`, `crate::`** — Axle has no user-side module
  hierarchy yet. Introduce alongside local imports if/when they land.
- **No glob `*`** — Rust itself discourages globs outside `tests` and
  `prelude`. Add only on demand.
- **No `pub use`** — all `use` directives are file-private. Visibility
  redesign (`export` / `pub`) is a separate initiative.

## Reference

- Lexer token: `Use` in `axle_lexer::token`
- AST: `axle_ast::declaration::use_decl::{UseDecl, UseTree, UseItem, PathSegment}`
- Parser: `axle_parser::declarations::use_decl::parse_use`
- Sema handler: `axle_sema::hir_builder::passes::on_use`
- Retired-token diagnostic: `axle_parser::messages::ERR_IMPORT_RETIRED`
