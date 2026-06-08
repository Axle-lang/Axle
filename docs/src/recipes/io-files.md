# Files and I/O

`std/io` ships the file-and-stream API. Three high-level classes
cover most needs :

- **`File`** — open-and-go : `readAll` / `writeAll` for whole-file
  operations.
- **`BufferedReader`** / **`BufferedWriter`** — line-by-line and
  chunked I/O, wrap a stream.
- **`Scanner`** — typed token reads (`nextI32`, `nextF64`, …).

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
    defer input.close();

    let reader : BufferedReader = new BufferedReader(input);
    defer reader.close();

    let count : i32 = 0;
    // readLine() throws EOFException at EOF — treat as the stop signal.
    try {
        while (true) {
            let line : string = reader.readLine();
            count = count + 1;
        }
    } catch e : IOException {
        // EOFException is a subclass — normal termination.
    }
    return count;
}
```

`BufferedReader` wraps a `FileInputStream` ; both need closing.
Defers run in LIFO order so `reader.close()` fires before
`input.close()`, which is the correct order.

## Line-by-line write

```axle
use std::io::BufferedWriter;
use std::io::FileOutputStream;
use std::collections::ArrayList;

fn writeLines(
  path : string, lines : ArrayList<string>
) : void throws IOException, IndexOutOfBoundsException {
    let output : FileOutputStream = new FileOutputStream(path, false);
    defer output.close();

    let writer : BufferedWriter = new BufferedWriter(output);
    defer writer.close();                       // close flushes too

    let i : i32 = 0;
    while (i < lines.size()) {
        writer.writeLine(lines.get(i));
        i = i + 1;
    }
}
```

The `append : boolean` parameter on `FileOutputStream` :
- `false` truncates the file before writing.
- `true` opens for append (writes go after existing content).

`writer.close()` flushes the buffer ; an explicit `flush()` is
only needed if you want to commit bytes before close (e.g. before
a long pause).

## Typed token reads — `Scanner`

```axle
use std::io::Scanner;
use std::io::FileInputStream;

fn sumIntegers(path : string) : i64 throws IOException, ParseException {
    let input : FileInputStream = new FileInputStream(path);
    defer input.close();

    let scanner : Scanner = new Scanner(input);
    defer scanner.close();

    let sum : i64 = 0;
    while (scanner.hasNextLine()) {
        let line : string = scanner.nextLine();
        // … parse line, e.g. nextI32 / nextI64 …
    }
    return sum;
}
```

`Scanner` exposes `nextLine` / `nextI32` / `nextI64` / `nextF64` —
each consumes tokens (whitespace-separated) and throws
`ParseException` if the token doesn't match the requested type.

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

fn processInMemory(payload : string) : string throws IOException {
    let input : ByteArrayInputStream = new ByteArrayInputStream(payload);
    defer input.close();

    let buffered : BufferedReader = new BufferedReader(/* wrap with FileInputStream-shaped … */);
    // … process …

    let output : ByteArrayOutputStream = new ByteArrayOutputStream();
    defer output.close();
    // … write …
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

## Patterns

### Atomic write through a temp file

```axle
fn writeAtomic(path : string, content : string) : void throws IOException {
    let tmp : string = path + ".tmp";

    let f : File = new File(tmp);
    defer f.close();
    f.writeAll(content);

    // Rename the temp over the target — see std/io::path for the API.
    // For now, this is a placeholder ; real code would call rename().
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
    ok      : boolean,
    content : string,
    constructor(ok : boolean, content : string) {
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
- [Error handling](../errors/error-handling.md) — `IOException` family
- [Strings and text](./strings-text.md) — for parsing what you read
- [Concept index](../language/concept-index.md) — every I/O concept cross-linked
