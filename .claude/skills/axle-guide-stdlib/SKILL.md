---
name: axle-guide-stdlib
description: "Task-shaped entry into changing the Axle standard library — adding or altering a method, a free function or a class; keeping the .axle surface and its Rust half in lock-step; the prelude decision that says which names are auto-imported; the doc comments that become the metadata blob; the FFI mangling rules; and the surface conventions a new module follows. Names the per-module design pages, the crate that proves coherence at build time, and the user-facing reference the change has to reach. Load when the change is to what a user can call, not to the compiler that calls it."
---

# Axle — the shipped library surface

The stdlib is two halves that must agree: a `.axle` module that declares the
surface, and a `native/<group>/<name>.rs` whose `#[axle_native]` shims implement
it. `axle_stdlib`'s `build.rs` walks both and **fails the build when they
diverge**, so a green `cargo build -p axle_stdlib` is proof of coherence — which
is also why the halves are never edited apart.

## The design pages, by module

- @docs/internal/stdlib/README.md — the index: what ships, how a module is reached, and the surface convention.
- @docs/internal/stdlib/surface-convention.md — the rules a new method or module follows, and what makes a name part of the library rather than the language.
- @docs/internal/stdlib/collections.md, `concurrent.md`, `core.md`, `io.md`, `lang.md`, `net.md`, `numeric.md`, `sys.md`, `text.md` and `time.md` — the per-module specs, one page per group. Read the one the change lands in; they are short and each carries its own decisions.

## The crate that holds both halves

- @crates/5-stdlib/axle_stdlib/README.md — the layout (`axle/` beside `native/`), how a module path is derived from the on-disk position, and the coherence walk.
- @crates/5-stdlib/axle_stdlib/axle/prelude.toml — the **prelude decision**, in the file itself: what is auto-imported (the exception hierarchy, `String`, the integer-typed system free functions, the stateful facades) and what needs an explicit `use` (collections, I/O, net, regex, time, boxing). The policy is stated at the top of the file; read it before adding a name to it.
- @docs/internal/runtime/modules/ffi-and-exceptions.md — the boundary the native half sits on, and the marshalling rules a new shim obeys.

## The parts a reader does not see

- @docs/internal/lsp/doc-comments.md — how `/** … */` on the `.axle` surface becomes the metadata blob and then the hover and completion a user reads.
- @docs/internal/runtime/README.md — the preloaded `.axle` modules and the archive they ship in; the stdlib and the runtime are separate staticlibs and the compiler links both.
- @crates/7-dev/axle_doc/README.md — the generator that turns the metadata into the published API reference.
- @.claude/rules/CONVENTIONS.md §10 — CONV-035: a stdlib change is user-visible, so `docs/` and the CHANGELOG move in the same commit as the `.axle` file.

A stdlib method is reached by a user, which makes it part of the language's
public surface: the reference page under [`docs/public/stdlib/`](../../../docs/public/stdlib/)
is generated from the metadata in the build, while the prose that says *why* a
module works the way it does belongs in `docs/internal/stdlib/`.

## When the native half is not the answer

- @docs/internal/runtime/modules/native-ir-leaves.md — the leaves that are folded into user code rather than called, and what that costs when one is stateful.
- @docs/internal/lsp/lints.md — a spelling rule about the surface that belongs in the editor rather than in a diagnostic.
