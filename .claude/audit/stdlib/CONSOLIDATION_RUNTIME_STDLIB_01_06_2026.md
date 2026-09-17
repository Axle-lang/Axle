# `axle_stdlib` IO — open split + residual dedups

> The runtime/stdlib consolidation is in place: the runtime ABI carries
> domain names (`axle_thread_spawn`/`axle_thread_await`,
> `axle_spawn_args_alloc`/`_free`, `live_task_count`), exception class
> names live in `axle_common::lang::exception_name`, the static facades
> (`System`/`Random`/`Math`, boxing types) delegate to free functions and
> carry no `handle` field, short import paths resolve through the module
> alias table, `ffi/libc/fs.axle` exists, and `std/io` is pure Axle over
> libc stdio (`native/io/` is a bare `mod.rs`, the async IO shim having moved
> to `native/net/async_io.rs`). The residuals are tracked in
> `.claude/roadmap/refactor.md` §10.1. This page holds only the design
> for the work that remains.

---

## 1 — Split `axle/io/io.axle` (CONV-018)

`crates/axle_stdlib/axle/io/io.axle` holds the whole `std/io` surface in
one file — two stream interfaces, nine classes, and a free `copy` helper.
That is one file carrying many responsibilities, which CONV-018 forbids.
`axle_internal_lint` `file-too-long` does not catch it (it scans `.rs` only), so the
split is a judgement item, not a mechanical gate.

`std/io` declares **no `#[axle_native]` stdlib symbols** — it is pure
Axle over the `std/ffi/libc/fs` bindings plus the `axle_libc_stdin` shim.
Because stdlib FFI mangling keys on the **file stem**, splitting a native
module would rename every symbol; here there are none, so the split is a
pure source reorganisation with **no ABI cascade**. The only constraint
is that every class stays reachable under the `std/io` module path the
samples import.

### Target tree

```
crates/axle_stdlib/axle/io/
├── mod.axle (or io.axle wiring)   InputStream / OutputStream interfaces,
│                                  the FileOpenMode enum, the free `copy`
│                                  helper, the i64↔ptr stream-handle seam
│                                  (asStream / streamHandle), the stdin shim
├── file.axle                      class File                (path facade)
├── streams/
│   ├── file_input.axle            class FileInputStream
│   ├── file_output.axle           class FileOutputStream
│   ├── byte_array_input.axle      class ByteArrayInputStream
│   └── byte_array_output.axle     class ByteArrayOutputStream
├── buffered/
│   ├── buffered_reader.axle       class BufferedReader
│   ├── buffered_writer.axle       class BufferedWriter
│   └── print_writer.axle          class PrintWriter
├── scanner.axle                   class Scanner   (over ByteArrayOutputStream + parseI32/I64/F64)
└── path.axle                      class Path      (already its own file)
```

### Shared seam placement

The `i64 ↔ ptr` cast helpers (`asStream`, `streamHandle`), the
`@link_name("axle_libc_stdin")` binding, the `FileOpenMode` enum, the
`InputStream` / `OutputStream` interfaces, and the free `copy(src, dst)`
helper are shared by several classes. They stay in the module's wiring
file so each class file holds exactly one class. The cross-class
dependencies to preserve when splitting:

- `BufferedReader.readLine` / `Scanner.nextLine` build lines through
  `ByteArrayOutputStream` — that class must resolve from `buffered/` and
  from `scanner.axle`.
- `BufferedReader` / `BufferedWriter` / `PrintWriter` take ownership of a
  `FileInputStream` / `FileOutputStream` handle at construction — the
  stream classes must resolve from `buffered/`.
- `File.openRead` / `openWrite` / `openAppend` return the file streams —
  `file.axle` depends on `streams/`.
- `Scanner` parses lines via `parseI32`/`parseI64`/`parseF64` from
  `std/text` — unchanged.

### Validation

All `tests/samples/compile_pass/stdlib/io/**` keep the same
`EXPECTED_EXIT`; `cargo test --workspace` stays green. No
`compile_fail/**` code changes (the split touches no sema gate).

---

## 2 — Optional native dedups

These reduce repetition in the surviving native shims; none is required
for correctness.

| Helper | Home | Replaces | Gain |
|---|---|---|---|
| ~~`with_or<T, R>(h, default, f)`~~ | landed as `with_or_default` (`native/handles.rs:80`), with a sibling `with_or_raise` (`:170`) | — | — |
| `HandleOps<T>` (typed wrapper) | `native/handles.rs` | repeated `::<File, …>` turbofish on every `with`/`with_locked` site | fixes `T` once |
| ~~`register_locked<T>(v)`~~ | landed (`native/handles.rs:54`) | — | — |
| ~~`Registry<V>` (generic)~~ | **withdrawn** — handles are raw pointers, there is no registry to generify (`native/handles.rs:1-14`); see `CONSOLIDATION_RUNTIME_STDLIB_legacy.md` E4 | — | — |

`HandleOps<T>` shape (illustrative, not normative):

```rust
// HandleOps::<File>::new(h).read(default, |f| f.exists())
struct HandleOps<T> { handle: i64, _t: PhantomData<T> }
impl<T: 'static> HandleOps<T> {
    fn read<R>(self, default: R, f: impl FnOnce(&T) -> R) -> R {
        with_or_default(self.handle, default, f)
    }
    fn write<R>(self, default: R, f: impl FnOnce(&mut T) -> R) -> R {
        with_locked(self.handle, default, f)
    }
}
```
