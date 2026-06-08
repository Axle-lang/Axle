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
| `ptr<T>` | Typed pointer — element type is `T`, deref and index through it know the stride |
| `ptr` | Opaque pointer — element type is unknown ; you can only pass it through to other FFI calls |

```axle
// Typed — you can index into it.
@link_name("strlen")
native fn strlen(s : ptr<i8>) : i64;

// Opaque — only useful as a token to pass back to libc.
@link_name("malloc")
native fn libc_malloc(n : i64) : ptr;

@link_name("free")
native fn libc_free(p : ptr) : void;
```

The opaque form has no element type ; dereference is rejected by
the parser. The typed form `ptr<T>` lets you `*p` or `p[i]`
through the typed projection.

## `unsafe { … }` blocks

Raw pointer access is intended to live inside an `unsafe { }`
block — a syntactic marker that says "I know this can crash if I
get it wrong" :

```axle
use std::ffi::libm::sqrt;

fn norm(xs : ptr<f64>, n : i64) : f64 {
    let acc : f64 = 0.0;
    unsafe {
        let i : i64 = 0;
        while (i < n) {
            acc = acc + xs[i] * xs[i];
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
    static fn isAscii(s : string) : boolean {
        return s.byteLength() == s.length();
    }
}

let ok : boolean = StringUtil.isAscii("hello");
```

Useful for free helpers that conceptually belong to a class. The
call form is `ClassName.method(args)` — same dot syntax as for
instance methods, but no receiver is synthesised. The compiler
emits it as a free function in the class's namespace.

Static methods are the recommended home for FFI wrappers that
want to live next to a domain class :

```axle
class Posix {
    @link_name("write")
    static native fn libc_write(fd : i32, buf : ptr<i8>, n : i64) : i64;

    static fn writeRaw(fd : i32, buf : ptr<i8>, n : i64) : i64 {
        unsafe { return Posix.libc_write(fd, buf, n); }
    }
}
```

## What's already in the stdlib

The `std::ffi::libc::*` modules carry the common bindings — no
need to re-declare them.

| Module | Wraps |
|---|---|
| [`std::ffi::libc::mem`](../stdlib/reference/ffi_libc_mem.md) | `malloc`, `free`, `memset` |
| [`std::ffi::libm`](../stdlib/reference/ffi_libm.md) | `sqrt`, `sin`, `cos`, `tan`, `asin`, `acos`, `atan`, `atan2`, `exp`, `log`, … (the libm transcendental set) |

Reach into them with a focused `use` :

```axle
use std::ffi::libm::sqrt;
use std::ffi::libc::mem::libc_malloc;
use std::ffi::libc::mem::libc_free;
```

The stdlib's own `std::numeric::math` provides Axle-friendly names
(`Math.sqrt(x)`, `Math.sin(x)`) layered on top — prefer those for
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
