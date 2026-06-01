# Summary

[Introduction](./introduction.md)
[Concept index](./concept-index.md)

# Getting started

- [Install the compiler](./install.md)
- [Build the compiler](./build.md)
- [Hello, Axle](./hello.md)
- [Editor support](./editor.md)

# The Axle language

- [Language tour](./language/tour.md)
- [Conventions](./language/conventions.md)
- [Memory model](./language/memory.md)
    - [`Shared<T>` reference counting](./language/shared.md)
- [SIMD and auto-vectorisation](./language/simd.md)
- [FFI — calling C from Axle](./language/ffi.md)
- [Annotations reference](./language/annotations.md)
- [Reading compiler errors](./language/errors.md)

# Recipes

- [Overview](./recipes/README.md)
- [Multithreading](./recipes/multithreading.md)
- [Concurrency primitives](./recipes/concurrency-primitives.md)
- [Collections](./recipes/collections.md)
- [Error handling](./recipes/error-handling.md)
- [Object-oriented programming](./recipes/oop.md)
- [Files and I/O](./recipes/io-files.md)
- [Strings and text](./recipes/strings-text.md)
- [Numeric and time](./recipes/numeric-time.md)
- [CLI tools and system](./recipes/cli-system.md)

# Under the hood

- [Overview](./internals/README.md)
- [Escape analysis and promotion](./internals/escape-and-promotion.md)
- [Loop and idiom rewrites](./internals/loop-and-idiom-rewrites.md)
- [Inlining and tail calls](./internals/inlining-and-tail-calls.md)
- [Refcount and transitions](./internals/refcount-and-transitions.md)
- [Exception dispatch](./internals/exception-dispatch.md)
- [SIMD CPU dispatch](./internals/simd-cpu-dispatch.md)

# Standard library

- [Overview](./stdlib/overview.md)
- [API reference (auto-generated)](./stdlib/reference/README.md)
    <!-- AXLE_DOC_REFERENCE_BEGIN -->
    - [`std/collections`](./stdlib/reference/collections.md)
    - [`std/concurrent`](./stdlib/reference/concurrent.md)
    - [`std/core/ascii`](./stdlib/reference/core_ascii.md)
    - [`std/core/bits`](./stdlib/reference/core_bits.md)
    - [`std/core/checks`](./stdlib/reference/core_checks.md)
    - [`std/core/util`](./stdlib/reference/core_util.md)
    - [`std/ffi/libc/fs`](./stdlib/reference/ffi_libc_fs.md)
    - [`std/ffi/libc/mem`](./stdlib/reference/ffi_libc_mem.md)
    - [`std/ffi/libm`](./stdlib/reference/ffi_libm.md)
    - [`std/io`](./stdlib/reference/io.md)
    - [`std/io/path`](./stdlib/reference/io_path.md)
    - [`std/lang`](./stdlib/reference/lang.md)
    - [`std/net`](./stdlib/reference/net.md)
    - [`std/net/dns`](./stdlib/reference/net_dns.md)
    - [`std/numeric/math`](./stdlib/reference/numeric_math.md)
    - [`std/numeric/random`](./stdlib/reference/numeric_random.md)
    - [`std/system`](./stdlib/reference/system.md)
    - [`std/system/cli`](./stdlib/reference/system_cli.md)
    - [`std/system/env`](./stdlib/reference/system_env.md)
    - [`std/system/log`](./stdlib/reference/system_log.md)
    - [`std/system/process`](./stdlib/reference/system_process.md)
    - [`std/system/sysinfo`](./stdlib/reference/system_sysinfo.md)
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
