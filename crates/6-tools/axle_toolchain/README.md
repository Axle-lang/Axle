# axle_toolchain

Builds `axle-toolchain`, the binary that fetches what a Windows link needs and
Axle cannot ship: the import libraries of the Windows SDK and the MSVC runtime.

They are Microsoft's. They are downloaded from Microsoft's servers, on the
user's machine, after the user accepts Microsoft's licence — never
redistributed by an Axle installer.

```text
axle-toolchain install --output <DIR> [--arch x86_64|aarch64] [--accept-license]
```

A user does not run it by hand: `axle toolchain install` runs it, checks what
it wrote, and puts the result where every later link finds it.

## Why it is its own binary

Because the compiler never does network. `axle.exe` links no HTTP client, no
TLS stack and no reader of Microsoft's package formats; all of that is here,
through the [`xwin`](https://github.com/Jake-Shadle/xwin) library, in a binary
that is run once per machine. For the same reason this crate depends on no
`axle_*` crate: it builds and runs without LLVM.

## What it fetches

One architecture, the desktop variant, and the **library** payloads only
(`CrtLibs`, `SdkLibs`, `Ucrt`). A link opens no header, and the headers are
most of the download.

## What it writes

The layout the compiler reads, described in
`docs/internal/codegen/binary/system-libs.md`:

```text
<DIR>/crt/lib/<arch>/
<DIR>/sdk/lib/um/<arch>/
<DIR>/sdk/lib/ucrt/<arch>/
```

It does not decide whether that directory is complete. The compiler owns the
list of libraries a link names, so `axle toolchain install` asks it.

## Layout

| File | Holds |
|---|---|
| `src/main.rs` | the command line and the exit code |
| `src/license.rs` | the licence question: only a plain `yes` accepts |
| `src/fetch.rs` | the request, the payload filter and the calls into `xwin` |
