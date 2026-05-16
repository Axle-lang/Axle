# Standard library overview

Axle's standard library lives at `crates/axle_stdlib/axle/`
(Axle source) plus a Rust-side companion at
`crates/axle_stdlib/src/native/` (the FFI implementations).
Every public symbol is reachable from user code via `use`:

```axle
use std::collections::ArrayList;
use std::numeric::random::nextI64;
use std::text::json::jsonValidate;
```

## Module map

| Module             | Purpose                                                   |
|--------------------|-----------------------------------------------------------|
| `std/core`         | Tiny pure helpers (`ascii`, `bits`, `checks`, `util`)     |
| `std/lang`         | Exception class hierarchy (Throwable, RuntimeException, …)|
| `std/collections`  | `ArrayList<T>`, `HashMap<K,V>`, `HashSet<T>` (i32 / i64 / f64 / string mono dims) |
| `std/numeric`      | `Math` constants & functions, `Random` PRNG               |
| `std/text`         | String utilities, JSON / CSV / URL / regex / UUID / hashing |
| `std/io`           | File I/O, path manipulation                               |
| `std/net`          | TCP / UDP sockets, DNS resolution                         |
| `std/time`         | Time, datetime, sleep                                     |
| `std/system`       | Process / env / sysinfo / log / CLI args                  |
| `std/concurrent`   | Mutex, channel, atomics                                   |

## API reference

The [auto-generated API reference](./reference/README.md) lists
every public class, interface, and free function in the stdlib
with the exact signature lifted from the `.axle` source. It is
re-generated on every documentation build by the `axle_doc`
crate:

```bash
cargo run --release -p axle_doc -- --out docs/src/stdlib/reference
mdbook build book
```

Doc comments in the source (`///` triple-slash) carry over to
the reference, so the canonical place to document a stdlib
symbol is right above its declaration in the `.axle` file —
not in this book.
