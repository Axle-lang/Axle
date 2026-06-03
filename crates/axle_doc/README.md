# axle_doc

Auto-generates the public stdlib API reference from the canonical `.axle` source files.

## What it does

Walks a root directory recursively (default: `crates/axle_stdlib/axle/`), tokenises every `*.axle` file via `axle_lexer`, and writes one markdown page per source file under an output directory (default: `docs/src/stdlib/reference/`). Each declaration is rendered with the `///` doc-comment block that preceded it, so prose written next to a class / function ships straight into the public book.

After the per-module pages are written, the tool:

1. Emits a `README.md` index at the root of the output directory, listing every module alphabetically.
2. Patches the mdBook `SUMMARY.md` between the markers `<!-- AXLE_DOC_REFERENCE_BEGIN -->` and `<!-- AXLE_DOC_REFERENCE_END -->` so the per-module pages become navigable chapters.

The patch is idempotent — re-running converges on the current module set, including module renames and removals (stale `*.md` files in the output root are deleted at the start of each run).

## Why lexer-only

`axle_doc` deliberately stops at the token stream. It needs to recognise:

- `///` doc-comment runs,
- `class` / `interface` / `fn` / `native fn` / `constructor` declaration headers,
- field declarations inside a class body.

Going through the parser, sema or codegen would force `axle_doc` to drag in the full LLVM toolchain. Keeping it on the lexer means it builds in seconds on a clean checkout and runs inside the docs CI job without LLVM installed.

## Module-label collapse

The stdlib convention is one `<name>.axle` per `<name>/` directory as the package entry point (e.g. `text/text.axle`, `collections/collections.axle`). When the leaf segment duplicates its parent, `axle_doc` collapses it:

- `numeric/random.axle` → slug `numeric_random`, label `std/numeric/random`.
- `text/text.axle`      → slug `text`,           label `std/text`.
- `text/json.axle`      → slug `text_json`,      label `std/text/json`.

This keeps the rendered nav clean (`std/text` parent before its submodules) and avoids `text/text` showing up as a separate entry.

## Running

```bash
cargo run --release -p axle_doc -- \
    --root    crates/axle_stdlib/axle \
    --out     docs/src/stdlib/reference \
    --summary docs/src/SUMMARY.md \
    --verbose
```

All four flags have sensible defaults; the bare `cargo run -p axle_doc` form works from the repo root.

## CLI

| Flag        | Default                              | Meaning                                                                 |
|-------------|--------------------------------------|-------------------------------------------------------------------------|
| `--root`    | `crates/axle_stdlib/axle`            | Directory scanned recursively for `*.axle` files.                       |
| `--out`     | `docs/src/stdlib/reference`          | Where per-module `.md` files and the `README.md` index are written.     |
| `--summary` | `docs/src/SUMMARY.md`                | mdBook summary to patch with auto-generated sub-entries (skipped if missing). |
| `-v` / `--verbose` | _off_                         | Prints one summary line per processed file.                             |

## `sitemap` sub-command

A sitemap must enumerate the *rendered* HTML, which only exists after
`mdbook build`. axle_doc itself runs before mdBook (it emits markdown),
so sitemap generation is a separate mode that walks the built tree:

```bash
mdbook build book
axle_doc sitemap --site book/book           # or --site public in CI
```

It writes `sitemap.xml` (one `<loc>` per page) and a `robots.txt` that
references it, both at the root of `--site`. `404.html` and mdBook's
`print.html` are excluded; `index.html` collapses to a trailing-slash
directory URL.

| Flag         | Default                                  | Meaning                                                            |
|--------------|------------------------------------------|--------------------------------------------------------------------|
| `--site`     | _(required)_                             | Directory of rendered mdBook HTML to enumerate.                    |
| `--base-url` | `$CI_PAGES_URL` → `https://doc.axle-lang.dev` | Canonical `<loc>` origin. Precedence: explicit flag, then `CI_PAGES_URL` (GitLab-provided), then the built-in default. CI passes the domain explicitly via the `PAGES_BASE_URL` pipeline variable, so the canonical origin can change without a rebuild. |

## Layer

L4 (handler). Stand-alone binary; not pulled in by any other compiler crate.

## Dependencies

`axle_lexer`, `axle_diagnostics`, `clap`. Nothing else from the compiler workspace — no parser, no sema, no codegen, no LLVM.
