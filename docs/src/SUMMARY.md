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
    <!-- AXLE_DOC_REFERENCE_END -->
