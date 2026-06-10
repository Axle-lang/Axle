# Files and I/O

`std/io` ships the file-and-stream API. Three high-level classes
cover most needs :

- **`File`** — open-and-go : `readAll` / `writeAll` for whole-file
  operations.
- **`BufferedReader`** / **`BufferedWriter`** — line-by-line and
  chunked I/O, wrap a stream.
- **`Scanner`** — typed line reads from standard input (`nextI32`,
  `nextF64`, …).

Every I/O class implements `Closeable` — pair every open with a
`defer close()`.

## Read a whole file

```axle
use std::io::File;
use std::lang::IOException;

fn loadText(path : string) : string throws IOException {
    let f : File = new File(path);
    defer f.close();
    return f.readAll();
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

`File.readAll()` slurps the entire file into a `string`. Only
appropriate for files that fit in memory.

## Write a whole file

```axle
fn saveText(path : string, content : string) : void throws IOException {
    let f : File = new File(path);
    defer f.close();
    f.writeAll(content);                        // truncates and writes
}
```

`writeAll` overwrites any existing content. For append semantics,
see `FileOutputStream(path, append: true)` below.

## Existence and metadata

```axle
fn dump(path : string) : void throws IOException {
    let f : File = new File(path);
    if (!f.exists()) {
        // File doesn't exist on disk yet ; treat as zero-byte.
        return;
    }
    let bytes : i64 = f.length();
    // … print bytes …
}
```

`exists()` and `length()` don't throw — they short-circuit on
errors.

## Line-by-line read

```axle
use std::io::BufferedReader;
use std::io::FileInputStream;

fn countLines(path : string) : i32 throws IOException {
    let input : FileInputStream = new FileInputStream(path);
    let reader : BufferedReader = new BufferedReader(input);
    defer reader.close();

    let count : i32 = 0;
    // readLine() returns "" at end of stream.
    let line : string = reader.readLine();
    while (!line.isEmpty()) {
        count = count + 1;
        line = reader.readLine();
    }
    return count;
}
```

`BufferedReader` takes ownership of the `FileInputStream` handle —
closing the reader closes the file, and the source stream becomes
inert, so one `defer reader.close()` covers both. `readLine()`
strips the trailing newline and returns `""` at end of stream ; a
blank line in the middle of a file also reads as `""`, so count
files containing blank lines another way (e.g. `readAll` plus a
newline scan).

## Line-by-line write

```axle
use std::io::BufferedWriter;
use std::io::FileOutputStream;
use std::collections::ArrayList;

fn writeLines(
  path : string, lines : ArrayList<string>
) : void throws IOException, IndexOutOfBoundsException {
    let output : FileOutputStream = new FileOutputStream(path, false);
    let writer : BufferedWriter = new BufferedWriter(output);
    defer writer.close();                       // close flushes too — and closes the stolen stream

    let i : i32 = 0;
    while (i < lines.size()) {
        writer.writeLine(lines.get(i));
        i = i + 1;
    }
}
```

The `append : bool` parameter on `FileOutputStream` :
- `false` truncates the file before writing.
- `true` opens for append (writes go after existing content).

`writer.close()` flushes the buffer ; an explicit `flush()` is
only needed if you want to commit bytes before close (e.g. before
a long pause).

## Typed reads from stdin — `Scanner`

`Scanner` reads **standard input** line by line and parses each
line as a typed value :

```axle
use std::io::Scanner;

fn sumIntegers() : i64 throws IOException, ParseException {
    let scanner : Scanner = new Scanner();
    defer scanner.close();

    let sum : i64 = 0;
    while (scanner.hasNextLine()) {
        sum = sum + scanner.nextI64();
    }
    return sum;
}
```

`Scanner` exposes `nextLine` / `nextI32` / `nextI64` / `nextF64` —
each reads one line and throws `ParseException` when the line
doesn't represent the requested type. For typed reads from a
**file**, read lines with `BufferedReader` and parse them with
`std::text` (`text::parseI32`, …).

## Append-only logging

```axle
use std::io::FileOutputStream;
use std::io::PrintWriter;

fn appendLog(path : string, message : string) : void throws IOException {
    let writer : PrintWriter = new PrintWriter(new FileOutputStream(path, true));
    defer writer.close();
    writer.println(message);                 // appends message + a newline
}
```

`append: true` opens at end-of-file ; concurrent writers from
separate processes will serialise on most OSes (POSIX guarantees
atomic append up to `PIPE_BUF` bytes).

## Chunked binary read

```axle
use std::io::FileInputStream;
use std::io::FileOutputStream;

fn copyStream(src : string, dst : string) : void throws IOException {
    let input : FileInputStream = new FileInputStream(src);
    defer input.close();

    let output : FileOutputStream = new FileOutputStream(dst, false);
    defer output.close();

    let b : i32 = input.read();          // next byte 0..255, or -1 at end
    while (b >= 0) {
        output.write(b);                 // writes the low 8 bits of b
        b = input.read();
    }
}
```

The byte streams are unbuffered and byte-oriented: `read()` returns the
next byte (0..255) or -1 at end of stream, and `write(b)` emits the low
8 bits of `b`. `available()` reports the bytes still remaining to EOF.
For bulk text, wrap the stream in a `BufferedReader`, or reach for
`File.readAll` / `File.writeAll`.

## In-memory streams

For tests or buffer manipulation without touching disk :

```axle
use std::io::ByteArrayInputStream;
use std::io::ByteArrayOutputStream;

fn copyThroughMemory(payload : string) : string throws IOException {
    let input : ByteArrayInputStream = new ByteArrayInputStream(payload);
    defer input.close();

    let output : ByteArrayOutputStream = new ByteArrayOutputStream();
    defer output.close();

    let b : i32 = input.read();              // next byte, or -1 at end
    while (b >= 0) {
        output.write(b);
        b = input.read();
    }
    return output.toString();
}
```

`ByteArrayInputStream(content)` is an in-memory read cursor: `read()`
returns the next byte (`-1` at end), alongside `available()`, `reset()`,
and `close()`.

## Console output — `PrintWriter`

`PrintWriter` wraps a `FileOutputStream` (e.g. stdout would be a
fixed path on POSIX `/dev/stdout`) and adds `print` / `println` /
`printf` :

```axle
use std::io::PrintWriter;
use std::io::FileOutputStream;

fn report(out : PrintWriter) : void throws IOException {
    out.println("== summary ==");
    out.print("count = ");
    out.println((42).toString());
}
```

For plain stdout / stderr, `Console.print` / `Console.println`
(auto-imported from the runtime, output-only) are the simpler choice.

## Whole-file copy

```axle
fn copy(src : string, dst : string) : void throws IOException {
    let s : File = new File(src);
    defer s.close();

    let d : File = new File(dst);
    defer d.close();

    d.writeAll(s.readAll());
}
```

Fine for small files. Large files should use the chunked variant
above to avoid pulling the whole content into RAM.

## Paths — `Path`

`std::io::path` (alias `std::path`) ships a `Path` class for
lexical path manipulation and direct file operations :

```axle
use std::path::Path;

fn main() : i32 throws IOException {
    let p : Path = Path.from("/tmp/notes/todo.txt");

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
| Build | `Path.from(s)`, `Path.cwd()`, `Path.exe()` |
| Lexical | `parent()`, `join(part)`, `fileName()`, `extension()`, `stripExtension()`, `normalize()`, `isAbsolute()`, `toString()` |
| Query | `exists()`, `isFile()`, `isDirectory()`, `size()`, `lastModified()` |
| Content | `readText()`, `writeText(s)`, `appendText(s)` |
| FS ops | `mkdir()`, `mkdirs()`, `delete()`, `rename(to)`, `copy(to)` |

Lexical operations accept both `/` and `\` separators and emit `/`.

## Patterns

### Atomic write through a temp file

```axle
use std::path::Path;

fn writeAtomic(path : string, content : string) : void throws IOException {
    let tmp : Path = Path.from(path + ".tmp");
    tmp.writeText(content);
    tmp.rename(path);                           // rename over the target
}
```

Writing to a temp file and renaming is the standard "don't leave a
half-written file" pattern.

### Read-process-write

```axle
fn transform(src : string, dst : string) : void throws IOException {
    let raw : string = readAllAndClose(src);
    let result : string = transformText(raw);
    writeAllAndClose(dst, result);
}

fn readAllAndClose(path : string) : string throws IOException {
    let f : File = new File(path);
    defer f.close();
    return f.readAll();
}

fn writeAllAndClose(path : string, content : string) : void throws IOException {
    let f : File = new File(path);
    defer f.close();
    f.writeAll(content);
}
```

Wrapping in helpers keeps `defer` scope tight — each open is paired
with a close within the helper.

## Common pitfalls

### Forgetting `defer close()`

```axle
fn leak() : string throws IOException {
    let f : File = new File("/tmp/data");
    return f.readAll();                         // file handle leaks !
}
```

Always pair :

```axle
fn ok() : string throws IOException {
    let f : File = new File("/tmp/data");
    defer f.close();
    return f.readAll();
}
```

### Catching `IOException` and continuing

```axle
fn fragile() : string {
    try {
        return loadText("/etc/missing");
    } catch e : IOException {
        return "";                              // looks safe …
    }
}
```

`""` is a poor sentinel — distinguishes neither "file empty" from
"file missing". Either propagate the exception or wrap with a
named result :

```axle
class LoadResult {
    ok      : bool,
    content : string,
    constructor(ok : bool, content : string) {
        this.ok = ok;
        this.content = content;
    }
}
```

### Using `readAll` on unbounded input

```axle
fn dangerous(path : string) : string throws IOException {
    let f : File = new File(path);
    defer f.close();
    return f.readAll();                         // OK for config files ; not for logs
}
```

For files larger than RAM, switch to chunked / line-by-line reads.

## See also

- [`std/io` reference](../stdlib/reference/io.md) — full API
- [`std/io/path` reference](../stdlib/reference/io_path.md) — the `Path` class
- [Error handling](../errors/error-handling.md) — `IOException` family
- [Strings and text](./strings-text.md) — for parsing what you read
- [Concept index](../language/concept-index.md) — every I/O concept cross-linked
