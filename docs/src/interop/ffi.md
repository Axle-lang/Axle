---
title: "FFI — calling C from Axle"
description: "Call libc, libm or any C-ABI symbol from Axle. The four ingredients — native fn, @link_name, raw pointers and unsafe — with worked examples."
tags: ["ffi", "interop", "c", "native", "unsafe"]
---

# FFI — calling C from Axle

When the stdlib doesn't already wrap what you need, Axle can call
libc, libm, or any other C-ABI symbol directly. Four ingredients :

- **`native fn`** — declares an external symbol (no body).
- **`@link_name("...")`** — pins the C-side name when it differs
  from the Axle binding identifier.
- **`ptr<T>` / `ptr`** — raw pointer types for C interop.
- **`unsafe { }`** — block-level marker for pointer-dereferencing
  code.

The stdlib already binds libc memory routines (`malloc`, `free`,
`memset`) and the libm transcendentals (`sqrt`, `sin`, `log`, …) —
import them from `std::ffi::libc::*` instead of re-declaring them.

## `native fn` + `@link_name`

```axle
@link_name("write")
native fn libc_write(fd : i32, buf : ptr<i8>, n : i64) : i64;

@link_name("getpid")
native fn libc_getpid() : i32;
```

- The Axle identifier (`libc_write`) is what your code calls.
- The annotation argument (`"write"`) is the symbol the linker
  resolves against — libc's POSIX `write(2)` in this case.
- `native fn` has **no body** — only a signature, terminated by
  `;`. The runtime resolver pulls the symbol from libc / libm at
  link time.

Without `@link_name`, the C-side symbol defaults to the Axle
identifier verbatim — useful when you're calling into your own C
code rather than libc.

```axle
@link_name("axle_app_compute_checksum")
native fn computeChecksum(data : ptr<i8>, len : i64) : i32;
```

The annotation lives on every `native fn` in
[`std::ffi::libm`](../stdlib/reference/ffi_libm.md) and
[`std::ffi::libc::mem`](../stdlib/reference/ffi_libc_mem.md) — read
them as worked examples of the pattern.

## `ptr<T>` and `ptr`

Raw pointers come in two flavours :

| Type | Meaning |
|---|---|
| `ptr<T>` | Typed pointer — element type is `T`, dereference (`*p`) reads one `T` |
| `ptr` | Opaque pointer — element type is unknown ; you can only pass it through to other FFI calls |

```axle
// Typed — you can dereference it.
@link_name("strlen")
native fn strlen(s : ptr<i8>) : i64;

// Opaque — only useful as a token to pass back to libc.
@link_name("malloc")
native fn libc_malloc(n : i64) : ptr;

@link_name("free")
native fn libc_free(p : ptr) : void;
```

The opaque form has no element type ; dereferencing it is
rejected. The typed form `ptr<T>` is dereferenced with `*p`
inside an `unsafe` block. To walk an array of elements, step the
address explicitly — cast the pointer to `i64`, add
`index × element size`, and cast back to `ptr<T>`.

## `unsafe { … }` blocks

Raw pointer access is intended to live inside an `unsafe { }`
block — a syntactic marker that says "I know this can crash if I
get it wrong" :

```axle
use std::ffi::libm::sqrt;

fn norm(xs : ptr<f64>, n : i64) : f64 {
    let acc : f64 = 0.0;
    unsafe {
        let base : i64 = xs as i64;
        let i : i64 = 0;
        while (i < n) {
            let p : ptr<f64> = (base + i * 8) as ptr<f64>;
            let v : f64 = *p;
            acc = acc + v * v;
            i = i + 1;
        }
    }
    return sqrt(acc);
}
```

> **Enforcement.** Raw-pointer operations — dereferencing a `ptr<T>`
> and `i64 ↔ ptr<T>` casts — are rejected outside an `unsafe { }`
> block with **E0707** at semantic-analysis time. The block itself
> lowers to an ordinary block at codegen; it carries no runtime cost,
> it only marks the unchecked region the gate allows.

## `static fn` — namespace-style class members

Static methods live inside a class but take no implicit `self` :

```axle
class StringUtil {
    static fn isAscii(s : string) : bool {
        let i : i32 = 0;
        let c : i32 = s.charAt(0);
        while (c >= 0) {
            if (c >= 128) { return false; }
            i = i + 1;
            c = s.charAt(i);
        }
        return true;
    }
}

let ok : bool = StringUtil::isAscii("hello");
```

Useful for free helpers that conceptually belong to a class. The
call form is `ClassName::method(args)` — statics are reached through
the `::` path, not the `.` operator (which is reserved for instance
members). The compiler emits a static method as a free function in
the class's namespace.

Static methods are the recommended home for FFI wrappers that
want to live next to a domain class — declare the `native fn` at
module level and wrap it :

```axle
@link_name("getpid")
native fn libc_getpid() : i32;

class Posix {
    static fn pid() : i32 {
        return libc_getpid();
    }
}

// Reach the static through `::`:
let p : i32 = Posix::pid();
```

## What's already in the stdlib

The `std::ffi::libc::*` modules carry the common bindings — no
need to re-declare them.

| Module | Wraps |
|---|---|
| [`std::ffi::libc::mem`](../stdlib/reference/ffi_libc_mem.md) | `malloc`, `calloc`, `realloc`, `free`, `memset`, `memcpy`, `memmove`, `memcmp`, `strlen`, `strcmp`, `strncmp` |
| [`std::ffi::libc::fs`](../stdlib/reference/ffi_libc_fs.md) | `fopen`, `fread`, `fwrite`, `fseek`, `ftell`, `fclose`, `rename`, `remove`, … (the C stdio set) |
| [`std::ffi::libc::cstr`](../stdlib/reference/ffi_libc_cstr.md) | C-string helpers (`strlen`, copy from an Axle `string`) |
| [`std::ffi::libm`](../stdlib/reference/ffi_libm.md) | `sqrt`, `sin`, `cos`, `tan`, `asin`, `acos`, `atan`, `atan2`, `exp`, `log`, … (the libm transcendental set) |

Reach into them with a focused `use` :

```axle
use std::ffi::libm::sqrt;
use std::ffi::libc::mem::libc_malloc;
use std::ffi::libc::mem::libc_free;
```

The stdlib's own `std::numeric::math` provides Axle-friendly names
(`Math::sqrt(x)`, `Math::sin(x)`) layered on top — prefer those for
ordinary numeric work. Drop down to `std::ffi::libm` only
when you need the raw FFI shape (e.g. for benchmarking).

## See also

- [Annotations reference](../vectorisation/annotations.md) — every `@…`
  annotation and where it applies.
- [Language tour](../language/tour.md) — the broader surface syntax.
- [Conventions](../language/conventions.md) — when to bridge to C vs stay
  in Axle.
- [Concept index](../language/concept-index.md) — `native fn`, `ptr<T>`,
  `unsafe { ... }`, and `static fn` cross-linked.
