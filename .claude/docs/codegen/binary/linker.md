# Linker — `lld-link` / `ld.lld` subprocess

`crates/axle_codegen/src/binary/linker.rs` — invokes `lld` as a subprocess to link the object file into a binary.

## Per-platform

| Target | lld binary | Main flags |
|---|---|---|
| Windows MSVC | `lld-link.exe` | `/OUT:`, `/SUBSYSTEM:CONSOLE`, libs as `.lib` |
| Linux ELF | `ld.lld` | `-o`, `-l<name>`, `-L<dir>` |
| macOS Mach-O | `ld.lld` (via `cc -fuse-ld=lld`) | `-o`, `-l<name>` |

On Unix, we drive `lld` via the C compiler (`cc -fuse-ld=lld`) so it picks up CRT files (`crt1.o`, `crtbegin.o`, etc.) and system library paths. lld stays the real linker via `-fuse-ld=lld` (short name — gcc rejects absolute paths there).

## Linux: naming fallback

PATH sometimes only has a versioned `ld.lld-NN` (Ubuntu split package). If the unversioned `ld.lld` doesn't exist, we drop a symlink in the scratch tempdir and point `-B <tempdir>` at the C compiler.

Preferred candidates:
```rust
const LLD_BINARY_CANDIDATES: &[&str] = &[
    "ld.lld",
    "ld.lld-25",
    "ld.lld-24",
    "ld.lld-18",  // version on recent Linux distros
    // ...
];
```

## Linked libraries

The linker call carries:
1. The user object file
2. `libaxle_runtime.a` (resolved via [`lib-lookup.md`](lib-lookup.md))
3. `libaxle_stdlib.a` (idem)
4. System libs (`-lpthread -ldl -lm -lrt -lutil` on glibc-style Linux)
5. CRT files (on Unix via the C compiler driver)

## Timeout

Today: no subprocess timeout. lld hangs are rare in practice. Adding a timeout would require `wait-timeout` dep or a thread+pipe. Tracked in [`.claude/roadmap/remaining.md`](../../../roadmap/remaining.md) §6.5.

## See also

- [`object-emit.md`](object-emit.md) — produces the object file we link
- [`lib-lookup.md`](lib-lookup.md) — Axle lib resolution
- [`target-spec.md`](target-spec.md) — TargetSpec dictates which lld binary
