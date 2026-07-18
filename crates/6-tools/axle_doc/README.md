# axle_doc

**Layer L4** — auto-generates the public stdlib API reference from the canonical `.axle` source files. Stand-alone
binary; not pulled in by any other compiler crate.

## What it does

Walks a root directory recursively (default: `crates/5-stdlib/axle_stdlib/axle/`), tokenises every `*.axle` file via
`axle_lexer`, and writes one structured `{slug}.json` per source file under an output directory (default:
`web/apps/docs/src/content/reference/`) plus an `index.json` listing every module. Each declaration carries the
doc-comment block that preceded it, so prose written next to a class / function ships straight into the reference.

The JSON model carries: the module description, each member's plain-text signature, the parsed
`@param` / `@return` / `@throws` tags, and the folded generic instantiations. Prose fields (`description`, `desc`,
param / returns / throws text) are rendered to **inline HTML** (Markdown code spans become `<code>`); the Svelte docs
site (`web/apps/docs`) consumes the JSON directly — its `MethodSummary` / `MethodDetail` components emit the prose with
`{@html}`, so no Markdown is re-parsed in JS.

## Doc comments — `///` lines and `/** … */` TS-doc blocks

Two comment styles are recognised:

- `///` line runs (the lexer surfaces these as tokens), and
- `/** … */` JSDoc / TS-doc blocks. The lexer *skips* block comments, so `axle_doc` re-reads the raw source to recover
  them (`extract/block_doc.rs`) and binds each block to the declaration it immediately precedes — reaching across an
  `@link_name(…)` annotation when one sits between. The whole stdlib documents with these blocks, so this is the primary
  channel.

The first block in a file is taken as the **module header**.

Inside a block, write a description followed by TS-doc tags — `@param <name> …`, `@return …`, `@throws <Type> …`,
`@since`, `@deprecated`. The description, the per-parameter notes, and the return / throws prose are carried in the
member's JSON entry (`@see` and any unrecognised tag are ignored):

```axle
/**
 * Insert or overwrite the value for a key.
 *
 * @param key   the lookup key
 * @param value the value to store
 * @return nothing; the map is mutated in place
 * @throws OutOfMemoryException when the backing buffer cannot grow
 */
fn put(key : K, value : V) : void { … }
```

## Type-suffixed shim runs are folded

When a module exposes a run of `__`-prefixed `@link_name` shims that differ only by a trailing type-suffix,
`axle_doc` folds them into a **single** synthetic entry showing the generic signature plus the concrete
instantiations as a list (`render/group.rs`), rather than one entry per suffix. (Pure-Axle generic containers
such as `HashMap<K, V>` monomorphise in the user compilation from a body carried in the metadata rather than
shipping per-instantiation `new` shims, so the folding applies to the FFI shim families.)

After the per-module files are written, the tool emits an `index.json` at the root of the output directory, listing
every module (slug + label) sorted by label. Stale `*.json` files in the output root are deleted at the start of each
run, so module renames and removals converge.

## Why lexer-only

`axle_doc` deliberately stops at the token stream. It needs to recognise:

- `///` doc-comment runs (tokens) and `/** … */` blocks (recovered from the raw source),
- `class` / `trait` / `fn` / `native fn` / `constructor` declaration headers,
- field declarations inside a class body.

Going through the parser, sema or codegen would force `axle_doc` to drag in the full LLVM toolchain. Keeping it on the
lexer means it builds in seconds on a clean checkout and runs inside the docs CI job without LLVM installed.

## Module-label collapse

The stdlib convention is one `<name>.axle` per `<name>/` directory as the package entry point (e.g. `text/text.axle`,
`collections/collections.axle`). When the leaf segment duplicates its parent, `axle_doc` collapses it:

- `numeric/random.axle` → slug `numeric_random`, label `std/numeric/random`.
- `text/text.axle`      → slug `text`, label `std/text`.
- `text/json.axle`      → slug `text_json`, label `std/text/json`.

This keeps the rendered nav clean (`std/text` parent before its submodules) and avoids `text/text` showing up as a
separate entry.

## Running

```bash
cargo run --release -p axle_doc -- \
    --root crates/5-stdlib/axle_stdlib/axle \
    --out  web/apps/docs/src/content/reference \
    --verbose
```

All flags have sensible defaults; the bare `cargo run -p axle_doc` form works from the repo root. In the web build the
tool is invoked by `web/tools/gen-reference.mjs`.

## CLI

| Flag               | Default                                  | Meaning                                                           |
|--------------------|------------------------------------------|------------------------------------------------------------------|
| `--root`           | `crates/5-stdlib/axle_stdlib/axle`                | Directory scanned recursively for `*.axle` files.                |
| `--out`            | `web/apps/docs/src/content/reference`    | Where per-module `{slug}.json` and the `index.json` are written. |
| `-v` / `--verbose` | _off_                                    | Prints one summary line per processed file.                      |

## Dependencies

`axle_lexer`, `axle_diagnostics`, `clap`, `serde`, `serde_json`. Nothing else from the compiler workspace — no parser,
no sema, no codegen, no LLVM.
