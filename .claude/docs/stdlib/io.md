# `std/io` + `std/io/path`

Class-based stream + file API. All stream classes implement `Closeable`.

## Async free functions

| fn | Signature | Throws |
|---|---|---|
| `readFileAsync(path)` | `(string) : Future<string>` | `IOException` |
| `writeFileAsync(path, data)` | `(string, string) : Future<void>` | `IOException` |

Both run the blocking filesystem call on an `Offload` worker thread (no readiness fd); the event loop stays free, and an error outcome is raised on the consuming thread at the `await`. See [`../sema/transforms/async-lowering.md`](../sema/transforms/async-lowering.md) §"IO as futures".

## `class File implements Closeable`

| Method | Signature | Throws |
|---|---|---|
| `constructor(path : string)` | `(string)` | — |
| `exists` | `() : bool` | — |
| `length` | `() : i64` | — |
| `delete` | `() : void` | `IOException` |
| `readAll` | `() : string` | `IOException` |
| `writeAll(content)` | `(string) : void` | `IOException` |
| `close` | `() : void` | `IOException` — no-op release for `Closeable` contract |

## `class BufferedReader implements Closeable`

Wraps a `FileInputStream`. Closing the BufferedReader closes the underlying file; the inner stream is inert after construction.

| Method | Signature | Throws | Notes |
|---|---|---|---|
| `constructor(input : FileInputStream)` | `(FileInputStream)` | — | Steals the inner file. |
| `readLine` | `() : string` | `IOException` | Strips trailing `\r?\n`. |
| `readAll` | `() : string` | `IOException` | |
| `close` | `() : void` | `IOException` | |

## `class BufferedWriter implements Closeable`

Wraps a `FileOutputStream`. Same ownership rule as BufferedReader.

| Method | Signature | Throws |
|---|---|---|
| `constructor(output : FileOutputStream)` | `(FileOutputStream)` | — |
| `write(content)` | `(string) : void` | `IOException` |
| `writeLine(content)` | `(string) : void` | `IOException` |
| `flush` | `() : void` | `IOException` |
| `close` | `() : void` | `IOException` |

## `class PrintWriter implements Closeable`

Wraps a `FileOutputStream` for formatted text output. For stdout use `Console.print` / `Console.println` directly.

| Method | Signature | Throws |
|---|---|---|
| `constructor(output : FileOutputStream)` | `(FileOutputStream)` | — |
| `print(text)` / `println(text)` / `printf(format)` | `(string) : void` | `IOException` |
| `close` | `() : void` | `IOException` |

## `class Scanner implements Closeable`

Stdin reader over the libc stdin `FILE*` (bound via the `axle_libc_stdin` runtime shim). A one-byte pushback slot lets `hasNextLine` look ahead for EOF without consuming the byte the next read returns. `nextI32` / `nextI64` / `nextF64` read a line and parse it via `std::text::{parseI32, parseI64, parseF64}`.

| Method | Signature | Throws |
|---|---|---|
| `nextLine` | `() : string` | `IOException` |
| `nextI32` / `nextI64` / `nextF64` | `() : i32` / `() : i64` / `() : f64` | `IOException`, `ParseException` |
| `hasNextLine` | `() : bool` | — |
| `close` | `() : void` | `IOException` |

## `class FileInputStream implements Closeable`

| Method | Signature | Throws |
|---|---|---|
| `constructor(path)` | `(string)` — handle 0 on missing file | — |
| `read` | `() : i32` — next byte 0..255, or -1 at end of stream | `IOException` |
| `available` | `() : i32` — bytes remaining to EOF | — |
| `close` | `() : void` | `IOException` |

## `class FileOutputStream implements Closeable`

| Method | Signature | Throws |
|---|---|---|
| `constructor(path, append)` | `(string, bool)` | — |
| `write(b)` | `(i32) : void` — writes the low 8 bits of `b` | `IOException` |
| `flush` | `() : void` | `IOException` |
| `close` | `() : void` | `IOException` |

## `class ByteArrayInputStream implements Closeable`

| Method | Signature | Throws |
|---|---|---|
| `constructor(content)` | `(string)` | — |
| `read` | `() : i32` — next byte 0..255, or -1 at end | — |
| `available` | `() : i32` | — |
| `reset` | `() : void` — rewind the cursor to 0 | — |
| `close` | `() : void` | `IOException` |

## `class ByteArrayOutputStream implements Closeable`

| Method | Signature | Throws |
|---|---|---|
| `write(s)` | `(string) : void` | — |
| `size` / `reset` / `toString` | `() : i32` / `() : void` / `() : string` | — |
| `close` | `() : void` | `IOException` |

> ❌ Missing: `interface InputStream` / `OutputStream` / `Reader` / `Writer` (gated on interface dispatch).

## `std/io/path` — `class Path`

Pure-Axle FS path: a regular heap class around `repr : string`. Lexical ops accept `/` and `\` (plus `X:` drive roots) and emit `/`; file I/O rides `std/ffi/libc/fs`, stat / mkdir / recursive delete / cwd / exe ride the `axle_rt_*` runtime shims (`std/ffi/runtime`). Static-style factories desugar via the zero-arg ctor.

| Method | Signature | Throws |
|---|---|---|
| `from(s)` / `cwd` / `exe` | `(string) : Path` / `() : Path` / `() : Path` | — |
| `parent` / `join(part)` | `() : Path` / `(string) : Path` | — |
| `fileName` / `extension` (Node-style `.txt`) | `() : string` | — |
| `stripExtension` / `normalize` | `() : Path` | — |
| `isAbsolute` / `exists` / `isFile` / `isDirectory` | `() : bool` | — |
| `toString` | `() : string` | — |
| `size` / `lastModified` | `() : i64` | `IOException` |
| `readText` | `() : string` | `IOException` |
| `writeText(content)` / `appendText(content)` | `(string) : void` | `IOException` |
| `mkdir` / `mkdirs` / `delete` | `() : void` | `IOException` |
| `rename(to)` / `copy(to)` | `(string) : void` | `IOException` |
