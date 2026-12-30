# `std/io` + `std/io/path`

**What it is.** Byte streams, files and paths. **Why it matters.** The streams are written in Axle over C file calls, so buffering and error paths are visible in one place. **How to use it.** Open a stream, read or write through its methods, and close it.

Class-based byte-stream + file API, all in `std/io`.

Streaming only: there is **no** whole-file `readAll` / `writeAll`. Content is read and written
through the streams (optionally wrapped by the buffered/text classes), so a
large file never has to live in memory at once.

Every stream satisfies `Closeable`. Polymorphism is at the trait boundary (`fn f(s : InputStream)`
accepts any concrete stream).

## Shape of the module

Every stream and file class is `Closeable`, so one `defer` line closes any of them. The two stream traits are the seam: a function that takes `InputStream` or `OutputStream` accepts any concrete stream.

```text
  trait Closeable
   ├── trait InputStream   ── FileInputStream · ByteArrayInputStream
   ├── trait OutputStream  ── FileOutputStream · ByteArrayOutputStream
   └── class File · BufferedReader · BufferedWriter · PrintWriter · Scanner
```

```axle
use std::io::File;
use std::io::BufferedReader;

fn firstLine(path : string) : string ! IOException, FileNotFoundException {
    let file : File = new File(path);
    if (!file.exists()) { return ""; }
    let reader : BufferedReader = BufferedReader.open(path);
    defer reader.close();
    return reader.readLine();
}
```

## What a path is worth

**Every open in this module goes through `axle_rt_file_open`, never libc's
`fopen`.**

A path is UTF-8 bytes, and the narrow C entry point renders those
bytes through the process ANSI code page on Windows: a name carrying anything
outside that page addresses the wrong file, or none.

The seam widens the name to UTF-16 and calls `_wfopen`, which is the same conversion `Path`'s stat and
directory operations already went through — so a name `Path` can reach is a
name `File` and the streams can address.

A name is all that carries; what is *at* it is a second question, answered below.

The mode does not cross the seam as text either. `axle_rt_file_open` takes a
code and the spelling lives in the runtime, so the `b` that keeps a stream
byte-exact cannot be left out of a call:

| Code | Spelling | Opens |
|---|---|---|
| `OPEN_READ` | `rb` | an existing file, read only |
| `OPEN_WRITE` | `wb` | created or truncated, write only |
| `OPEN_APPEND` | `ab` | created if missing, written past the end |
| `OPEN_UPDATE` | `r+b` | an existing file, read and written at any position, nothing truncated |
| `OPEN_RECREATE` | `w+b` | created or truncated, read and written at any position |

The two positional modes are what a file read and rewritten in place needs (an
archive, a region file). `std/ffi/libc/fs` still binds `fopen` for a caller
that wants ISO C directly, and its doc says why a user-chosen name does not
belong there; nothing in `std/io` or `std/io/path` calls it.

Two consequences worth stating.

A path longer than `MAX_PATH` opens, because
the seam hands `_wfopen` the same verbatim form the Win32 calls get.

A **directory** given to `FileInputStream` raises `FileNotFoundException` with a
message naming the directory rather than "file not found". The seam answers
null for a directory in the read mode, and the stream class asks the path's
kind on that failure to tell the two apart.

The C library does not promise to
refuse it — a `fopen` that opens a directory leaves the `EISDIR` for the first
`read` — so the refusal is the seam's own, made by asking the kind of the
object it just opened, on both platforms.

## `trait InputStream : Closeable`

| Method | Signature | Throws |
|---|---|---|
| `read` | `() : i32` — next byte 0..255, or -1 at EOF | `IOException` |
| `readBytes(buf, offset, len)` | `(i8[], i64, i64) : i64` — bytes read, or -1 at EOF | `IOException` |
| `skip(n)` | `(i64) : i64` — bytes actually skipped | `IOException` |
| `available` | `() : i64` — non-blocking lower bound; 0 at EOF/closed | — |
| `close` | `() : void` | `IOException` |

`i32` for the single byte is deliberate: a signed `i8` cannot distinguish -1
(EOF) from byte `0xFF`. `close()` is redeclared on the trait so a
polymorphic `stream.close()` dispatches against `InputStream`'s own row.

## `trait OutputStream : Closeable`

| Method | Signature | Throws |
|---|---|---|
| `write(b)` | `(i32) : void` — writes the low 8 bits of `b` | `IOException` |
| `writeBytes(buf, offset, len)` | `(i8[], i64, i64) : void` | `IOException` |
| `flush` | `() : void` | `IOException` |
| `close` | `() : void` | `IOException` |

## `class File : Closeable`

A path wrapper that owns no open handle; it hands back open streams the
caller closes. No whole-file shortcut — use `openRead` / `openWrite` /
`openAppend`.

`exists` asks the path's kind, so a **directory** counts — the
same answer `Path::exists` gives to that path — while `length` answers 0,
a directory being no file.

Whether the thing at the path can be *read* is
`openRead`'s question, not `exists`'.

| Method | Signature | Throws |
|---|---|---|
| `File(path : string)` | `(string)` | — |
| `exists` | `() : bool` | — |
| `length` | `() : i64` | — |
| `delete` | `() : void` | `IOException` |
| `openRead` | `() : FileInputStream` | `FileNotFoundException` |
| `openWrite` | `() : FileOutputStream` (truncate) | `IOException` |
| `openAppend` | `() : FileOutputStream` (append) | `IOException` |
| `close` | `() : void` — no-op release for `Closeable` | `IOException` |

## `class FileInputStream : InputStream`

`handle : i64` holds the libc `FILE*` (0 once closed).

| Method | Signature | Throws |
|---|---|---|
| `FileInputStream(path)` | `(string)` — opens through `axle_rt_file_open`; a null answer throws | `FileNotFoundException` |
| `static fromFile(file)` | `(File) : FileInputStream` | `FileNotFoundException` |
| `read` / `readBytes` / `skip` / `available` / `close` | (the `InputStream` contract) | `IOException` |

## `class FileOutputStream : OutputStream`

`handle : i64` holds the libc `FILE*` (0 once closed).

| Method | Signature | Throws |
|---|---|---|
| `FileOutputStream(path, mode)` | `(string, FileOpenMode)` — the variant selects the open code | `IOException` |
| `static fromFile(file)` | `(File) : FileOutputStream` (truncate) | `IOException` |
| `write` / `writeBytes` / `flush` / `close` | (the `OutputStream` contract) | `IOException` |

`write` raises when the byte was not accepted. `flush` and `close` (and the
same two on `BufferedWriter` and `PrintWriter`) raise when the buffered bytes
could not be written or the descriptor could not be closed; `close` releases the
handle first, so a failed flush leaves nothing open. The `drop` that runs when an
object dies still open has no caller to tell and ignores both. `FileInputStream.skip`
answers the bytes actually skipped, never past the end, and `available` answers 0 on
a descriptor that cannot seek.

## `enum FileOpenMode as i32`

`READ = 0`, `WRITE = 1`, `APPEND = 2`. The write-open mode for
`FileOutputStream` (`File.openWrite` passes `WRITE`, `File.openAppend`
passes `APPEND`). `FileOutputStream` refuses `READ` with an `IOException`: a
read-only descriptor could only drop every write. `use std::io::FileOpenMode`
resolves it in user code.

## `class ByteArrayInputStream : InputStream`

In-memory read cursor over an `i8[]`. `read` returns -1 at EOF without throwing.
`len` is clamped to `data.length` at construction, so a caller's miscount reads
short rather than reaching past the buffer.

| Method | Signature | Throws |
|---|---|---|
| `ByteArrayInputStream(data, len)` | `(i8[], i64)` — takes `data` without copying it: the stream owns the buffer from then on and releases it, and the caller's binding is consumed; `len` clamped to `data.length` | — |
| `static fromString(s)` | `(string) : ByteArrayInputStream` — copies the bytes | — |
| `read` / `skip` / `available` | (the `InputStream` contract) | — |
| `readBytes` | (the `InputStream` contract) | `IOException` if the window reaches past `buf` |
| `reset` | `() : void` — rewind the cursor to 0 | — |
| `close` | `() : void` — no-op | `IOException` |

## `class ByteArrayOutputStream : OutputStream`

Growable in-memory `i8[]` sink.

| Method | Signature | Throws |
|---|---|---|
| `ByteArrayOutputStream()` | `()` — 16-byte initial capacity, grows on demand | — |
| `write(b)` | (the `OutputStream` contract) | — |
| `writeBytes(buf, offset, len)` | (the `OutputStream` contract) | `IOException` if the window reaches past `buf` |
| `toByteArray` / `toString` | `() : i8[]` / `() : string` | — |
| `size` / `reset` | `() : i64` / `() : void` | — |
| `flush` / `close` | `() : void` — no-ops | `IOException` |

Both in-memory streams measure a `(offset, len)` window against the buffer with
the same `spanFits` the file streams use, and **refuse** rather than clamp a
window that reaches past it — a miscount is a caller error, not a short read, so
it is reported instead of silently serving a prefix. `toString` hands the
backing store straight to the string seam, which copies; there is no
intermediate array.

## Closing

`close()` is the contract: it is idempotent, it gives the descriptor back, and a
program may call it as often as it likes. The five `FILE*`-backed classes
(`FileInputStream`, `FileOutputStream`, `BufferedReader`, `BufferedWriter`,
`PrintWriter`) also declare a `drop()` that gives the descriptor back when the
object dies still open (writers flush first), so an object kept in a field and
abandoned without `close()` does not leak it. The E0511 check keeps enforcing
the explicit `close()` for a local. `Scanner` owns no descriptor: it wraps the
process-wide stdin.

A class that declares its own `drop()` is bound by the user program to the
destructor compiled into `stdlib.bc` (`HirClassExport::has_destructor`,
`hir_builder::stdlib_class::register_dtor`), not re-synthesised from its fields:
only the body knows what it releases, and `BufferedReader::drop` releases its
buffer itself.

## Text wrappers over a file stream

`BufferedReader` / `BufferedWriter` / `PrintWriter` add line- and
text-oriented access on top of a file stream. Each takes ownership of the
source stream's open handle at construction (the source is left inert) and
holds it as an `i64`.

`BufferedReader` pulls its bytes a block at a time (`fread`, 4 KiB) into its
own buffer and scans lines in memory, so the cross-boundary read is paid once
per block rather than once per byte.

- `BufferedReader(input : FileInputStream)` or `BufferedReader.open(path)` —
  `readLine() : string` (strips a trailing `\r?\n`; "" at EOF, an
  `IOException` when the read fails),
  `hasMoreLines() : bool` (drains-checked against the block — no pushback
  needed now that the lookahead is in memory), `close()`. A `\r` not followed
  by `\n` is line content, as is a `\r` that ends the file — so a lone-CR
  file round-trips its CRs rather than losing them. `hasMoreLines` answers
  `true` for a read that failed, so a loop over it reaches the `readLine` that
  raises instead of ending as if the file did.
- `BufferedWriter(output : FileOutputStream)` — `write(content)`,
  `writeLine(content)`, `flush()`, `close()`.
- `PrintWriter(output : FileOutputStream)` — `print` / `println` / `printf`
  (verbatim, no substitution), `flush()`, `close()`. For stdout use the bare
  `print` / `println` ([`../runtime/console.md`](../runtime/console.md)).

Both writers send a text by its length: a NUL inside it is written like any other
byte. They raise an `IOException` when the stream takes only a part of it.

## Which calls wait

A regular file answers at once. A pipe, a FIFO or a terminal answers when somebody writes, and that may be another task of the same carrier. Each class asks which one it holds when it takes the handle, and keeps the answer in `mayWait`.

| The handle is | A read, a write or a flush |
|---|---|
| a regular file | runs in place: a hand-off would cost more than the call |
| anything else | goes through a `@wait(parks)` native of `std/io` (`__stdioRead` and its siblings), whose work runs on a worker |

- **The caller's buffer never leaves its thread.** The worker reads into one of its own, and the bytes are copied in where the wait ends.
- **A text reader takes one line per wait.** `BufferedReader` and `Scanner` ask a pipe for a line rather than a full block: the writer may hold the next line until it has an answer to this one.
- **Three calls still hold the carrier**: opening a FIFO nobody has opened at the other end, closing a stream, and the flush a destructor makes.
- **`BufferedReader.readLine` in a launched function** cuts at each refill, so a file read line by line keeps no stack either.

## Stream utilities

- `copy(src : InputStream, dst : OutputStream) : i64` —
  streams every remaining byte through a fixed 8 KiB buffer (no whole-stream
  buffering), returning the total copied. Accepts any concrete stream.

## `class Scanner : Closeable`

Stdin reader over the libc stdin `FILE*` (bound via the `axle_libc_stdin`
runtime shim). Its text arrives a line at a time into a buffer of its own, so
`hasNextLine` keeps the line it found for the read that follows, and nothing past
that line is taken from stdin. `nextI32` / `nextI64` / `nextF64` read a line and
parse it via `std::text::{parseI32, parseI64, parseF64}`. Every reading method
advances the buffer, so each declares `mut self`; a `let` binding of a `Scanner`
calls them, as for any object.

| Method | Signature | Throws |
|---|---|---|
| `Scanner()` | `()`, binds the stdin handle; takes no argument | — |
| `nextLine` | `() : string` | `IOException` |
| `nextI32` / `nextI64` / `nextF64` | `() : i32` / `() : i64` / `() : f64` | `IOException`, `ParseException` |
| `hasNextLine` | `() : bool` | — |
| `close` | `() : void` | `IOException` |

## Deferred (pending compiler support)

These await front-end / runtime work and are intentionally absent:

- **Stream waits a launched function awaits** (`FileInputStream` /
  `FileOutputStream`, via the `Offload` worker). The architecture is settled —
  the wait lives on the concrete file streams, never on `File` — and no
  implementation exists: neither the twins nor their native shims are written.
  The one open question is marshalling an `i8[]` buffer to an instance
  `extern "C" fn` on a handle class, a shape the socket futures (scalars and
  strings only) have not exercised.
- **Polymorphic buffering** (`BufferedInputStream` / `BufferedOutputStream`
  wrapping any `InputStream` / `OutputStream`). Blocked on a trait-typed field
  owning its declarer, which sema refuses (E0709) for lack of a class to release it. The text wrappers above are the file-only alternative.

## `std/io/path` — `class Path`

Pure-Axle FS path: a regular heap class around `repr : string`. Lexical ops
accept `/` and `\` (plus `X:` drive roots) and emit `/`; opening rides
`std/ffi/file`'s `fileOpen`, the reads and writes on the stream it hands
back ride `std/ffi/libc/fs`, and stat / mkdir / recursive delete / cwd / exe
ride the `axle_rt_*` runtime shims (`std/ffi/path`). Static-style factories
desugar via the zero-arg ctor.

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

`parent` of a root-level entry is the root (`/a` gives `/`, `C:/a` gives `C:/`). `copy` reads the source whole and closes it before opening the destination, so copying a file onto itself keeps its content; a short write raises `IOException`.

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| Marshalling an `i8[]` buffer to an instance `extern "C" fn` on a handle class | Not exercised by any binding; the socket futures only carry scalars and strings. | The FFI marshalling layer in `axle_runtime`. |
| `BufferedInputStream` / `BufferedOutputStream` over any stream | Not implemented. Needs a trait-typed field that owns its declarer (refused today, E0709). | The release of a trait-typed field's object. |

