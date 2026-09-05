# axle_stdlib_drift

Answers one question: **do the stdlib artefacts embedded in this binary still
describe the stdlib on disk?**

`axle_stdlib` bakes `stdlib.bc` and `stdlib_meta.bin` into its rlib with
`include_bytes!`, and every driver that links it — `axle.exe`, `axle-lsp`,
`axle-mcp` — carries that snapshot. `cargo build -p axle_stdlib` refreshes the
snapshot without relinking any driver, so the binary already on disk keeps
answering from the previous stdlib: same schema, same class names, stale facts.
[`source_drift`] turns that silent window into a diagnostic.

## Why it is its own crate

Because of where the answer must *not* live. `axle_stdlib` is built
`crate-type = ["staticlib", "rlib"]`, and the staticlib is linked into every
program the compiler produces. An archive fuses its codegen units into one
object, so the linker's choice is all-or-nothing: the tree walk this check
performs — `read_dir`, `metadata`, `Path::join` — names `std` entry points, and
one of them in that object pulls `std`'s own unit, the panic hook, the DWARF
backtrace reader and the symbol demangler into a `fn main() { return 0; }`.

A cargo feature would not have closed it. Features unify across a build graph,
so any command that also builds `axle_cli` would switch the walk back on for the
archive — and nothing would go red, which is the failure mode
`tools/watchdogs/check_no_std_in_runtime_leaf.sh` exists to prevent. A separate
crate cannot be pulled in by unification.

## Layout

The digest itself is computed by `axle_stdlib/build_modules/fingerprint.rs`,
included here by `#[path]` and by `axle_stdlib/build.rs`. One text, two
includers: the side that *stamps* the digest and the side that *re-computes* it
cannot disagree about how the tree is hashed.
