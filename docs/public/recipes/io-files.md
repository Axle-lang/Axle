---
title: "Files and I/O"
description: "Read and write files and streams in Axle with std/io: the Path whole-file helpers, the File handle, buffered and byte streams, Scanner, and the error handling that filesystem work needs."
tags: ["io", "files", "filesystem", "streams"]
---

# Files and I/O

`std/io` ships the file-and-stream API. Pick the tool by how much data you
move and how you want to see it:

| You want to | Reach for | Shape |
|---|---|---|
| read or write a small file in one call | `Path` (`readText`, `writeText`, `appendText`) | whole file as one `string` |
| check existence, size or delete a file | `File` | a path wrapper |
| read lines from a file | `BufferedReader` over a `FileInputStream` | one line per call |
| write lines or text to a file | `BufferedWriter` or `PrintWriter` over a `FileOutputStream` | streamed |
| move raw bytes | `FileInputStream` / `FileOutputStream` | one byte or a buffer per call |
| parse typed values from standard input | `Scanner` | one typed line per call |
| work in memory, for tests | `ByteArrayInputStream` / `ByteArrayOutputStream` | a buffer |

```text
  file on disk
     │
     ├── Path::readText() ───────────────▶ string (whole file)
     │
     ├── FileInputStream ──▶ BufferedReader ──▶ readLine() ──▶ one line
     │        (bytes)          (wraps it)
     │
     └── FileOutputStream ─▶ BufferedWriter ──▶ writeLine() ─▶ file
              (bytes)           (wraps it)       (flushed by close)
```

Every stream class is `Closeable`. Pair every open with a `defer close()`, or
declare it as a `try (f : T = …) { … }` resource.
There is no whole-file `File.readAll` or `writeAll`: reach for
`Path::readText` and `writeText` for small files, and stream the bytes for
large ones.

> **Note**
> Every call on this page is **blocking**: it returns when the kernel has the
> bytes, and it holds the thread it was made on. Sockets have an event-loop
> form; files do not (see [File reads in tasks](#file-reads-in-tasks)).

## Read a whole file

```axle
use std::io::path::Path;
use std::lang::IOException;

fn loadText(path : string) : string ! IOException {
    return Path::from(path).readText();         // slurps the whole file
}

fn main() : i32 {
    try {
        let s : string = loadText("/etc/hostname");
        // … use s …
        return 0;
    } catch e : IOException {
        return 1;
    }
}
```

`Path::readText()` reads the entire file into a `string`. Use it only for files
that fit in memory.

## Write a whole file

```axle
use std::io::path::Path;

fn saveText(path : string, content : string) : void ! IOException {
    Path::from(path).writeText(content);        // truncates and writes
}
```

`writeText` replaces any existing content. `appendText` adds to the end. For
streamed appends, see [Append-only logging](#append-only-logging).

## Existence and metadata

```axle
use std::io::File;

fn dump(path : string) : void ! IOException {
    let f : File = new File(path);
    defer f.close();
    if (!f.exists()) {
        // An absent file reads as zero bytes.
        return;
    }
    let bytes : i64 = f.length();
    // … print bytes …
}
```

| `File` method | Returns | Effect |
|---|---|---|
| `exists()` | `bool` | `true` when the path names an existing file; does not throw |
| `length()` | `i64` | size in bytes; `0` when the file is absent; does not throw |
| `delete()` | `void` | remove the file; throws `IOException` |
| `openRead()` | `FileInputStream` | open for reading; throws `FileNotFoundException` |
| `openWrite()` | `FileOutputStream` | open for writing; truncates |
| `openAppend()` | `FileOutputStream` | open for appending |
| `close()` | `void` | no-op: a `File` holds no open handle |

A `File` is `Closeable`, so the compiler still wants a visible `close()` even
though it does nothing. Pair it with `defer` like any other resource.

## Line-by-line read

```axle
use std::io::BufferedReader;
use std::io::FileInputStream;

fn countLines(path : string) : i32 ! IOException, FileNotFoundException {
    let reader : BufferedReader = new BufferedReader(new FileInputStream(path));
    defer reader.close();

    var count : i32 = 0;
    // readLine() returns "" at end of stream.
    var line : string = reader.readLine();
    while (!line.isEmpty()) {
        count = count + 1;
        line = reader.readLine();
    }
    return count;
}
```

`BufferedReader` takes ownership of the `FileInputStream` it wraps: closing
the reader closes the file. Construct the stream **inline**, in the wrapper's
constructor as above, rather than binding it to its own local. A named stream
is tracked as a second resource that would demand its own `close()`. The
inline stream belongs wholly to the reader, so one `defer reader.close()`
covers both.

`readLine()` strips the trailing newline and returns `""` at end of stream. A
read that fails raises an `IOException`; it is never reported as the end.
A blank line in the middle of a file also reads as `""`, so count files that
contain blank lines another way, for example with `Path::readText` and a
newline scan.

`hasMoreLines()` is the explicit end-of-stream test if you want a `while`
guard that reads better than comparing against `""`:

```axle
use std::io::BufferedReader;
use std::io::FileInputStream;

fn firstLine(path : string) : string ! IOException, FileNotFoundException {
    let reader : BufferedReader = BufferedReader::open(path);
    defer reader.close();
    if (reader.hasMoreLines()) {
        return reader.readLine();
    }
    return "";
}
```

`BufferedReader::open(path)` is the static shortcut that builds the file
stream for you. It is the same as the inline `new BufferedReader(new
FileInputStream(path))`.

## Line-by-line write

```axle
use std::io::BufferedWriter;
use std::io::FileOutputStream;
use std::io::FileOpenMode;
use std::collections::ArrayList;

fn writeLines(
  path : string, lines : ArrayList<string>
) : void ! IOException {
    let writer : BufferedWriter = new BufferedWriter(new FileOutputStream(path, FileOpenMode::WRITE));
    defer writer.close();                       // close flushes too, and closes the wrapped stream

    var i : i32 = 0;
    while (i < lines.size()) {
        writer.writeLine(lines.get(i) ?? "");   // in range: never null
        i = i + 1;
    }
}
```

`FileOpenMode` decides how the file is opened:

| Mode | Effect |
|---|---|
| `FileOpenMode::READ` | read-only open (used by readers) |
| `FileOpenMode::WRITE` | truncate the file, then write |
| `FileOpenMode::APPEND` | write after the existing content |

`writer.close()` flushes the buffer. An explicit `flush()` is needed only when
you want the bytes on disk before close, for example before a long pause.

## Typed reads from standard input: `Scanner`

`Scanner` reads **standard input** one line at a time, and parses each line as
a typed value:

```axle
use std::io::Scanner;

fn sumIntegers() : i64 ! IOException, ParseException {
    let scanner : Scanner = new Scanner();
    defer scanner.close();

    var sum : i64 = 0;
    while (scanner.hasNextLine()) {
        sum = sum + scanner.nextI64();
    }
    return sum;
}
```

| `Scanner` method | Returns | Effect |
|---|---|---|
| `nextLine()` | `string` | the next line, without its newline |
| `hasNextLine()` | `bool` | `true` while a line remains |
| `nextI32()` / `nextI64()` / `nextF64()` | number | one line parsed as that type; throws `ParseException` if it is not one |

`Scanner` has one constructor, and it binds to stdin. To parse typed values
from a **file**, read the lines with `BufferedReader` and parse each one with
`std::text` (`text::parseI32` and friends).

## Append-only logging

```axle
use std::io::FileOutputStream;
use std::io::FileOpenMode;
use std::io::PrintWriter;

fn appendLog(path : string, message : string) : void ! IOException {
    let writer : PrintWriter = new PrintWriter(new FileOutputStream(path, FileOpenMode::APPEND));
    defer writer.close();
    writer.println(message);                 // writes message and a newline
}
```

`FileOpenMode::APPEND` opens at the end of the file. Append mode positions
every write at the end of the file.

## Chunked binary copy

```axle
use std::io::FileInputStream;
use std::io::FileOutputStream;
use std::io::FileOpenMode;

fn copyStream(src : string, dst : string) : void ! IOException, FileNotFoundException {
    let input : FileInputStream = new FileInputStream(src);
    defer input.close();

    let output : FileOutputStream = new FileOutputStream(dst, FileOpenMode::WRITE);
    defer output.close();

    var b : i32 = input.read();          // next byte 0..255, or -1 at end
    while (b >= 0) {
        output.write(b);                 // writes the low 8 bits of b
        b = input.read();
    }
}
```

The byte streams are unbuffered and byte-oriented. `read()` returns the next
byte (0 to 255), or `-1` at end of stream. `write(b)` emits the low 8 bits of
`b`. `available()` reports the bytes still left to end of file. Each byte is a
separate call, which is simple but slow for large files. For bulk data, use
`readBytes` / `writeBytes` with a buffer, or wrap the stream in a
`BufferedReader`.

### Copying a whole stream in one call

`std::io::copy(src, dst)` moves every remaining byte from an `InputStream` into
an `OutputStream` and returns the number of bytes copied:

```axle
use std::io::FileInputStream;
use std::io::FileOutputStream;
use std::io::FileOpenMode;
use std::io::copy;

fn mirror(src : string, dst : string) : i64 ! IOException, FileNotFoundException {
    let input : FileInputStream = new FileInputStream(src);
    defer input.close();
    let output : FileOutputStream = new FileOutputStream(dst, FileOpenMode::WRITE);
    defer output.close();
    return copy(input, output);
}
```

## In-memory streams

For tests, or for building a buffer without touching disk:

```axle
use std::io::ByteArrayInputStream;
use std::io::ByteArrayOutputStream;

fn copyThroughMemory(payload : string) : string ! IOException {
    let input : ByteArrayInputStream = ByteArrayInputStream::fromString(payload);
    defer input.close();

    let output : ByteArrayOutputStream = new ByteArrayOutputStream();
    defer output.close();

    var b : i32 = input.read();              // next byte, or -1 at end
    while (b >= 0) {
        output.write(b);
        b = input.read();
    }
    return output.toString();
}
```

`ByteArrayInputStream::fromString(s)` copies a string's bytes into an in-memory
read cursor. `read()` returns the next byte, or `-1` at the end, and
`available()`, `skip()`, `reset()` and `close()` complete the input side. The
constructor `new ByteArrayInputStream(data, len)` wraps an existing `i8[]`
buffer of `len` bytes without copying it.

`ByteArrayOutputStream` collects written bytes. `toString()` reads them back as
a `string`, `toByteArray()` as an `i8[]`, and `size()` reports the count.

## Console output: `PrintWriter`

`PrintWriter` wraps a `FileOutputStream` and adds `print`, `println` and
`printf`:

```axle
use std::io::PrintWriter;
use std::io::FileOutputStream;

fn report(out : PrintWriter) : void ! IOException {
    out.println("== summary ==");
    out.print("count = ");
    out.println((42).toString());
}
```

`printf` takes a single format string; it does not format arguments. Build the
text with `+` or a `StringBuilder` before the call.

For plain standard output and error, the prelude's `print`, `println`,
`eprint` and `eprintln` are the simpler choice: they need no stream object.

## Whole-file copy

```axle
use std::io::path::Path;

fn copy(src : string, dst : string) : void ! IOException {
    Path::from(dst).writeText(Path::from(src).readText());
}
```

`Path` also has a direct `copy(to)` method. Either form is fine for small
files. For large files, use the chunked copy above so the content is not held
in RAM all at once.

## Paths: `Path`

`std::io::path` ships a `Path` class for lexical path work and direct file
operations:

```axle
use std::io::path::Path;

fn main() : i32 ! IOException {
    let p : Path = Path::from("/tmp/notes/todo.txt");

    let dir : Path = p.parent();              // /tmp/notes
    dir.mkdirs();                             // create, parents included

    p.writeText("first line\n");
    p.appendText("second line\n");
    let text : string = p.readText();

    if (!p.exists() || !p.isFile())        { return 1; }
    if (!p.extension().equals(".txt"))     { return 2; }
    if (!p.fileName().equals("todo.txt"))  { return 3; }

    p.delete();
    return 0;
}
```

| Group | Methods |
|---|---|
| Build | `Path::from(s)`, `Path::cwd()`, `Path::exe()` |
| Lexical | `parent()`, `join(part)`, `fileName()`, `extension()`, `stripExtension()`, `normalize()`, `isAbsolute()`, `toString()` |
| Query | `exists()`, `isFile()`, `isDirectory()`, `size()`, `lastModified()` |
| Content | `readText()`, `writeText(s)`, `appendText(s)` |
| Filesystem | `mkdir()`, `mkdirs()`, `delete()`, `rename(to)`, `copy(to)` |

Lexical operations accept both `/` and `\` as separators on input, and emit
`/`. `size()` and `lastModified()` throw `IOException`, while `exists()`,
`isFile()` and `isDirectory()` answer without throwing.

## Patterns

### Atomic write through a temporary file

```axle
use std::io::path::Path;

fn writeAtomic(path : string, content : string) : void ! IOException {
    let tmp : Path = Path::from(path + ".tmp");
    tmp.writeText(content);
    tmp.rename(path);                           // rename over the target
}
```

Writing to a temporary file and renaming it over the target is the standard
way to avoid leaving a half-written file behind.

### Read, process, write

```axle
use std::io::path::Path;

fn transformText(raw : string) : string {
    return raw.toUpperCase();
}

fn transform(src : string, dst : string) : void ! IOException {
    let raw : string = Path::from(src).readText();
    let result : string = transformText(raw);
    Path::from(dst).writeText(result);
}
```

`Path::readText` and `writeText` open, transfer and close in one call, so the
whole-file case needs no `defer`.

### File reads in tasks

A read of a regular file runs **on the carrier**: a task that reads holds that
thread until the read returns. Reads `spawn`ed onto tasks
that share a carrier run one after another. Reads spread over several carriers
by the pool run side by side. `spawn` gives each read a task of its own, but
the reads overlap only as far as the pool places them.

A pipe or a terminal is different: it answers when somebody writes, so a worker
waits for it and the task is parked. A socket is watched by the event loop, which is how thousands of socket waits overlap: see
[Sockets, DNS and HTTP](../concurrency/sockets-dns-http.md).

For the full job of reading several files in parallel and joining the
results, see [Concurrency recipes](./concurrency.md).

## Common pitfalls

### Forgetting `defer close()` on a stream

```axle
use std::io::FileInputStream;

fn leak(path : string) : i32 ! IOException, FileNotFoundException {
    let input : FileInputStream = new FileInputStream(path);
    return input.read();                        // E0511: no close() on this path
}
```

You cannot actually forget: a `Closeable` resource that some path leaves open
is rejected at compile time with **E0511**, not leaked at run time. The check
follows every path that ends the resource's life: each `return`, each `break` /
`continue` that leaves the block declaring it, and the end of that block. A
`close()` on one branch, or inside a loop that may run zero times, does not
cover the other path:

```axle
use std::io::FileInputStream;

fn firstByte(path : string, skip : bool) : i32 ! IOException, FileNotFoundException {
    let input : FileInputStream = new FileInputStream(path);
    if (skip) {
        return -1;                       // ✗ E0511 — `input` is still open on this path
    }
    let b : i32 = input.read();
    input.close();
    return b;
}

fn main() : i32 ! IOException, FileNotFoundException {
    return firstByte("data.bin", false);
}
```

Pair the open with a `defer close()`, which closes at every exit of its block:

```axle
use std::io::FileInputStream;

fn ok(path : string) : i32 ! IOException, FileNotFoundException {
    let input : FileInputStream = new FileInputStream(path);
    defer input.close();
    return input.read();
}
```

When the resource lives for one block, `try (…)` declares and closes it in one
place, the early `return` inside it included:

```axle
use std::io::FileInputStream;

fn firstByte(path : string, skip : bool) : i32 ! IOException, FileNotFoundException {
    try (input : FileInputStream = new FileInputStream(path)) {
        if (skip) {
            return -1;
        }
        return input.read();
    }
}
```

Handing the resource on also ends your duty: `return input` gives it to the
caller, and passing it to a parameter declared `own` gives it to the callee,
which must then close it on every path. A throw is not a path the check
follows, so a `close()` written after a call that may throw is accepted; a
`defer` or `try (…)` is what closes it on that path as well.

The whole-file helpers `Path::readText` and `writeText` close their own handle,
so they need no `defer`.

### Catching `IOException` and continuing

```axle
use std::io::path::Path;

fn loadText(path : string) : string ! IOException {
    return Path::from(path).readText();
}

fn fragile() : string {
    try {
        return loadText("/etc/missing");
    } catch e : IOException {
        return "";                              // looks safe …
    }
}
```

`""` is a poor sentinel: it cannot tell "file empty" from "file missing".
Either propagate the exception, or return a record that names the outcome. A
`struct` is the right shape for that: plain data with no identity, copied by
value, built from a literal.

```axle
use std::io::path::Path;

fn loadText(path : string) : string ! IOException {
    return Path::from(path).readText();
}

struct LoadResult {
    ok      : bool;
    content : string;
}

fn tryLoad(path : string) : LoadResult {
    try {
        return LoadResult { ok: true, content: loadText(path) };
    } catch e : IOException {
        return LoadResult { ok: false, content: "" };   // the miss is explicit in `ok`
    }
}
```

The caller reads `result.ok` to tell a real miss from an empty file, instead
of overloading `""` to mean both.

### Using `readText` on unbounded input

```axle
use std::io::path::Path;

fn dangerous(path : string) : string ! IOException {
    return Path::from(path).readText();         // fine for config files; not for logs
}
```

`readText` pulls the whole file into a `string`. For files larger than RAM,
switch to chunked or line-by-line reads.

## Limits / Uncabled

| Feature | State | Workaround |
|---|---|---|
| Whole-file `File.readAll` / `writeAll` | Not provided | `Path::readText` / `writeText` for small files; streams for large ones |
| `Scanner` on a file | Not provided: its only constructor binds stdin | `BufferedReader` plus `std::text` parsers |
| Asynchronous file I/O (`await` on a read or write) | Not provided: files have no readiness to wait on | Run file work in a `spawn`ed task, or use sockets for overlap |
| Stream-object form of stdout or stderr | `PrintWriter` wraps a `FileOutputStream` only | `print`, `println`, `eprint`, `eprintln` from the prelude |
| `PrintWriter.printf` with arguments | Takes one format string; no argument list | Build the text first with `+` or `StringBuilder` |
| Random access (seek, positioned reads) | Not provided in `std/io` | Read the bytes you need through a stream, or work on an in-memory copy |

## See also

- [`std/io` reference](../stdlib/reference/io.md): full API
- [`std/io/path` reference](../stdlib/reference/io_path.md): the `Path` class
- [Error handling](../errors/error-handling.md): the `IOException` family
- [Strings and text](./strings-text.md): parsing what you read
- [Concept index](../language/concept-index.md): every I/O concept cross-linked
