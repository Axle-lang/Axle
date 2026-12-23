# Summary

# Getting started

- [Install the compiler](./getting-started/install.md)
- [Build the compiler](./getting-started/build.md)
  - [On Windows](./getting-started/build-windows.md)
- [Hello, Axle](./getting-started/hello.md)
- [Projects and dependencies](./getting-started/projects.md)
- [Editor support](./getting-started/editor.md)

# Learning the language

- [Language tour](./language/tour.md)
- [Concept index](./language/concept-index.md)
- [Enums](./language/enums.md)
- [Pattern matching](./language/pattern-matching.md)
- [Generics and traits](./language/generics-and-traits.md)
- [Conventions](./language/conventions.md)

# Memory and ownership

- [Memory model](./memory/memory.md)
- [Structs: `copy` and `own`](./memory/structs-copy-and-own.md)
- [`Shared<T>` reference counting](./memory/shared.md)
- [Escape analysis and promotion](./memory/escape-and-promotion.md)
- [Refcount and transitions](./memory/refcount-and-transitions.md)

# Vectorisation

- [SIMD and auto-vectorisation](./vectorisation/simd.md)
- [Annotations reference](./vectorisation/annotations.md)
- [SIMD CPU dispatch](./vectorisation/simd-cpu-dispatch.md)

# Optimisations

- [Overview](./optimisations/README.md)
- [Memory placement](./optimisations/memory-placement.md)
- [Bounds-check elimination](./optimisations/bounds-checks.md)
- [Arithmetic strength reduction](./optimisations/arithmetic.md)
- [Inlining, tail calls, and whole-program merge](./optimisations/inlining-and-lto.md)
- [Atomic cells lower to one instruction](./optimisations/atomics.md)
- [What the compiler tells LLVM](./optimisations/llvm-attributes.md)

# Concurrency

- [Tasks and async](./concurrency/tasks-and-async.md)
- [The task world](./concurrency/tasks.md)
- [The async world](./concurrency/async.md)
- [How a coroutine works](./concurrency/coroutines.md)
- [Futures and await](./concurrency/futures.md)
- [Async I/O — sockets and HTTP](./concurrency/async-io.md)
- [Concurrency primitives](./concurrency/concurrency-primitives.md)
- [Channels, latches, semaphores and atomics](./concurrency/concurrency-primitive-reference.md)

# Errors and exceptions

- [Reading compiler errors](./errors/errors.md)
- [Declaration and trait diagnostics](./errors/declaration-diagnostics.md)
- [Task, ownership and copy diagnostics](./errors/task-and-memory-diagnostics.md)
- [Error handling](./errors/error-handling.md)
- [Exception dispatch](./errors/exception-dispatch.md)

# Interop (C / FFI)

- [FFI — calling C from Axle](./interop/ffi.md)
- [Exporting to C](./interop/exporting.md)

# Recipes

- [Overview](./recipes/README.md)
- [Collections](./recipes/collections.md)
- [Object-oriented programming](./recipes/oop.md)
- [Traits in classes](./recipes/traits-in-classes.md)
- [Runtime type tests](./recipes/runtime-type-tests.md)
- [Files and I/O](./recipes/io-files.md)
- [Strings and text](./recipes/strings-text.md)
- [Numeric and time](./recipes/numeric-time.md)
- [CLI tools and system](./recipes/cli-system.md)
- [Concurrency recipes](./recipes/concurrency.md)

# Compiler internals

- [Overview](./internals/README.md)
- [Loop and idiom rewrites](./internals/loop-and-idiom-rewrites.md)
- [Inlining and tail calls](./internals/inlining-and-tail-calls.md)
- [Runtime and stdlib inlining](./internals/runtime-inlining.md)

# Toolchain

- [Command-line reference](./toolchain/cli.md)
- [The manifest](./toolchain/manifest.md)

# Standard library

- [Overview](./stdlib/overview.md)
- [API reference (auto-generated)](./stdlib/reference/README.md)
    <!-- AXLE_DOC_REFERENCE_BEGIN -->
    - [`std/collections`](./stdlib/reference/collections.md)
    - [`std/collections/arraylist`](./stdlib/reference/collections_arraylist.md)
    - [`std/collections/hashmap`](./stdlib/reference/collections_hashmap.md)
    - [`std/collections/hashset`](./stdlib/reference/collections_hashset.md)
    - [`std/concurrent`](./stdlib/reference/concurrent.md)
    - [`std/core/ascii`](./stdlib/reference/core_ascii.md)
    - [`std/core/bits`](./stdlib/reference/core_bits.md)
    - [`std/core/bytes`](./stdlib/reference/core_bytes.md)
    - [`std/core/checks`](./stdlib/reference/core_checks.md)
    - [`std/core/util`](./stdlib/reference/core_util.md)
    - [`std/ffi/args`](./stdlib/reference/ffi_args.md)
    - [`std/ffi/env`](./stdlib/reference/ffi_env.md)
    - [`std/ffi/file`](./stdlib/reference/ffi_file.md)
    - [`std/ffi/libc/cstr`](./stdlib/reference/ffi_libc_cstr.md)
    - [`std/ffi/libc/fs`](./stdlib/reference/ffi_libc_fs.md)
    - [`std/ffi/libc/mem`](./stdlib/reference/ffi_libc_mem.md)
    - [`std/ffi/libm`](./stdlib/reference/ffi_libm.md)
    - [`std/ffi/panic`](./stdlib/reference/ffi_panic.md)
    - [`std/ffi/path`](./stdlib/reference/ffi_path.md)
    - [`std/io`](./stdlib/reference/io.md)
    - [`std/io/path`](./stdlib/reference/io_path.md)
    - [`std/lang`](./stdlib/reference/lang.md)
    - [`std/net`](./stdlib/reference/net.md)
    - [`std/net/dns`](./stdlib/reference/net_dns.md)
    - [`std/numeric/math`](./stdlib/reference/numeric_math.md)
    - [`std/numeric/random`](./stdlib/reference/numeric_random.md)
    - [`std/sys`](./stdlib/reference/sys.md)
    - [`std/sys/cli`](./stdlib/reference/sys_cli.md)
    - [`std/sys/env`](./stdlib/reference/sys_env.md)
    - [`std/sys/process`](./stdlib/reference/sys_process.md)
    - [`std/sys/sysinfo`](./stdlib/reference/sys_sysinfo.md)
    - [`std/system/log`](./stdlib/reference/system_log.md)
    - [`std/text`](./stdlib/reference/text.md)
    - [`std/text/boxing`](./stdlib/reference/text_boxing.md)
    - [`std/text/checksum`](./stdlib/reference/text_checksum.md)
    - [`std/text/csv`](./stdlib/reference/text_csv.md)
    - [`std/text/encoding`](./stdlib/reference/text_encoding.md)
    - [`std/text/escape`](./stdlib/reference/text_escape.md)
    - [`std/text/hashing`](./stdlib/reference/text_hashing.md)
    - [`std/text/json`](./stdlib/reference/text_json.md)
    - [`std/text/regex`](./stdlib/reference/text_regex.md)
    - [`std/text/url`](./stdlib/reference/text_url.md)
    - [`std/text/uuid`](./stdlib/reference/text_uuid.md)
    - [`std/text/version`](./stdlib/reference/text_version.md)
    - [`std/time`](./stdlib/reference/time.md)
    - [`std/time/datetime`](./stdlib/reference/time_datetime.md)
    <!-- AXLE_DOC_REFERENCE_END -->
