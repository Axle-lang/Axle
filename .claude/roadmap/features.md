# Features ✨

> One of the seven thematic files of the ledger. The `§N.M` numbers are
> **stable identifiers**: they do not follow the order of the document and do not change
> when an entry moves to another file. The table that says which file each
> id lives in is in [`README.md`](README.md).

*New language / stdlib capabilities. §3 (native→Axle) and §15 (audit workstreams) are the large strategic workstreams.*

---

## Index

| id | title | severity | category |
|---|---|---|---|
| `§77` | No operator overloading | 🔴 | Language surface — types, syntax, ergonomics |
| `§78` | A payload enum cannot carry another one | 🔴 | Language surface — types, syntax, ergonomics |
| `§38` | A `static` field is a constant, not yet mutable storage | 🟡 | Language surface — types, syntax, ergonomics |
| `§70` | `ptr<T>` is not a first-class type | 🟡 | Language surface — types, syntax, ergonomics |
| `§71` | No block carries a value, so `unsafe` is not an expression | 🟡 | Language surface — types, syntax, ergonomics |
| `§72` | An `extern "C"` call is not an unsafe operation | 🟡 | Language surface — types, syntax, ergonomics |
| `§79` | No directory visibility nor port | 🟡 | Language surface — types, syntax, ergonomics |
| `§0.07` | Narrowing casts — what the proof does not reach yet | 🟡 | Language surface — types, syntax, ergonomics |
| `§83` | A trait-typed field does not carry a property | 🟡 | Language surface — types, syntax, ergonomics |
| `§84` | Enum modernisation: what still blocks it | 🟡 | Language surface — types, syntax, ergonomics |
| `§253` | No default parameter | 🟡 | Language surface — types, syntax, ergonomics |
| `§112` | A `match` pattern covers neither a tuple nor a float literal | 🟢 | Language surface — types, syntax, ergonomics |
| `§5.11` | Trait / generics surface — residual edges | 🟢 | Language surface — types, syntax, ergonomics |
| `§5.12` | Overload resolution — no ambiguity detection | 🟢 | Language surface — types, syntax, ergonomics |
| `§866` | D2 « A+ »: what remains after `extends`, `impl Trait for X` and `E::from` | 🟠 | Language surface — types, syntax, ergonomics |
| `§867` | No copy nor growth of a generic `T[]`: each container redoes it by hand, element by element | 🟡 | Language surface — types, syntax, ergonomics |
| `§868` | A generic that is valid for a value is refused (E0513) when instantiated with a class | 🟢 | Language surface — types, syntax, ergonomics |
| `§869` | `if` is not an expression (D11, decided) | 🟡 | Language surface — types, syntax, ergonomics |
| `§872` | Safe numerics: finish the batch, `+ - *` still wraps | 🟡 | Language surface — types, syntax, ergonomics |
| `§870` | `Trait::m(s)` consumes a struct | 🟢 | Language surface — types, syntax, ergonomics |
| `§73` | No compile-time assertion | 🟢 | Language surface — types, syntax, ergonomics |
| `§21.8` | `T \| null` on a value type **owning a resource** | 🟢 | Language surface — types, syntax, ergonomics |
| `§4.1` | Handles in a user class: tag or generation first | 🟢 | Language surface — types, syntax, ergonomics |
| `§251` | No loop label | 🟢 | Language surface — types, syntax, ergonomics |
| `§252` | A reserved word is reserved everywhere, and the diagnostic does not say so | 🟢 | Language surface — types, syntax, ergonomics |
| `§3.5` | Lambdas — the captures that are still refused | — | Language surface — types, syntax, ergonomics |
| `§5.6` | Match exhaustiveness beyond `bool` | — | Language surface — types, syntax, ergonomics |
| `§5.7` | Loose-numeric `Return` / `CallArgument` (design discussion) | — | Language surface — types, syntax, ergonomics |
| `§15.5` | Syntax coherence sweep — remainder | — | Language surface — types, syntax, ergonomics |
| `§27` | Field privacy stops at the stdlib threshold | — | Language surface — types, syntax, ergonomics |
| `§28` | A struct literal initialises a field the site does not see | — | Language surface — types, syntax, ergonomics |
| `§230` | The `for … of` loop does not express what `while` still covers | — | Language surface — types, syntax, ergonomics |
| `§292` | No constant associated with a type | — | Language surface — types, syntax, ergonomics |
| `§293` | `mut` on a parameter carries two meanings | — | Language surface — types, syntax, ergonomics |
| `§297` | `drop()` names the destructor with Rust's word for « free » | — | Language surface — types, syntax, ergonomics |
| `§302` | Surface ergonomics: the proposals of the second review | — | Language surface — types, syntax, ergonomics |
| `§497` | No runtime `assert`, and the only hard-abort primitive is an `extern "C"` of the `ffi/` module | 🟡 | Language surface — types, syntax, ergonomics |
| `§499` | No breaking-change policy, and nothing measures what breaking changes break | 🟡 | Language surface — types, syntax, ergonomics |
| `§507` | An aggregate has only one owner: no implicit copy, `own` to transfer, `share` to share | 🟠 | Language surface — types, syntax, ergonomics |
| `§508` | Three optimisations depend on the whole program, so they change without the line changing | 🟡 | Language surface — types, syntax, ergonomics |
| `§509` | A getter that returns an owned field leaks the whole object, with no diagnostic | 🟠 | Language surface — types, syntax, ergonomics |
| `§510` | Low-level control stops at `extern "C"` | 🟡 | Language surface — types, syntax, ergonomics |
| `§511` | Concurrency exposes two entry points for a thread, and a `join` that throws on the happy path | 🟢 | Language surface — types, syntax, ergonomics |
| `§512` | The same intent has several call forms in the stdlib | 🟢 | Language surface — types, syntax, ergonomics |
| `§513` | `type X = Y` creates a distinct type, not an alias | 🟡 | Language surface — types, syntax, ergonomics |
| `§582` | `==` compares content: exact mixed numbers, tuples and `T[N]` remain to do | 🟡 | Language surface — types, syntax, ergonomics |
| `§583` | `Path` cannot list a folder | 🟠 | Standard library and native → Axle migration |
| `§611` | `copy` duplicates neither a function value, nor a `Weak<T>`, nor a nullable struct | 🟢 | Memory and ownership |
| `§483` | A `match` pattern refuses a value `struct` while the class works | 🟠 | Language surface — types, syntax, ergonomics |
| `§484` | Memory surface: what remains after `share` / `unshare` / `new T[n]` | — | Language surface — types, syntax, ergonomics |
| `§485` | Range types, numeric analysis and multidimensional iteration | — | Language surface — types, syntax, ergonomics |
| `§488` | A task that parks while holding a lock is seen by no one | 🟡 | Language surface — types, syntax, ergonomics |
| `§486` | A strong reference cycle of `Shared<T>` is not detected | 🟠 | Language surface — types, syntax, ergonomics |
| `§263` | The failure must travel in the value flow, no longer in a per-thread state | 🟠 | Exceptions and errors |
| `§6.12` | Strict LLVM-EH (re-open when inkwell exposes funclets) | — | Exceptions and errors |
| `§15.1` | Exception capture `!` postfix + `Result<T, E>` / `Option<T>` | — | Exceptions and errors |
| `§257` | An exception wrap loses the cause, and nothing converts at propagation | — | Exceptions and errors |
| `§301` | « Bug-adjacent » error families require a declaration | — | Exceptions and errors |
| `§117` | A FIFO's open or close and a destructor's flush hold the carrier | 🟠 | Concurrency, async and I/O |
| `§130` | A `Thread` that is not joined keeps its registry slot forever | 🟠 | Concurrency, async and I/O |
| `§86` | `axle_mutex_destroy` has no producer | 🟢 | Concurrency, async and I/O |
| `§139` | The offload pool has a ceiling: beyond it, the blocking spellings queue up there | 🟢 | Concurrency, async and I/O |
| `§5.13` | Socket streams are handles, and need not be | — | Concurrency, async and I/O |
| `§5.9` | Async — remaining ergonomic & cooperative work | — | Concurrency, async and I/O |
| `§15.4` | Async follow-ups — reactor, scheduler, lifted gates | — | Concurrency, async and I/O |
| `§3.1` | Why it matters | — | Standard library and native → Axle migration |
| `§3.2` | What blocks pure-Axle collections (LANGUAGE features) | — | Standard library and native → Axle migration |
| `§3.3` | Migration state — what is pure Axle, what stays native | — | Standard library and native → Axle migration |
| `§3.4` | Mid-term enabler: `axle_runtime::syscall` layer | — | Standard library and native → Axle migration |
| `§3.7` | Pure-Axle (regular/heap) stdlib classes | — | Standard library and native → Axle migration |
| `§11.2` | Stdlib modules outstanding | — | Standard library and native → Axle migration |
| `§20` | Unsigned integers — missing stdlib surface | — | Standard library and native → Axle migration |
| `§15.6` | Stdlib Rust→Axle migration — detailed plan | — | Standard library and native → Axle migration |
| `§298` | `@upsert`: five public roles for an idiom probe | — | Standard library and native → Axle migration |
| `§299` | Stdlib module naming: stutter and catch-all | — | Standard library and native → Axle migration |
| `§300` | `Thread` absent from the prelude | — | Standard library and native → Axle migration |
| `§5.10` | Field reclaim still flow-insensitive | 🟢 | Memory and ownership |
| `§127` | The program entry point: the design is settled, nothing is built | 🟠 | Project, CLI, modules and entry point |
| `§254` | No automatic module discovery | 🟢 | Project, CLI, modules and entry point |
| `§861` | Two modules of the same crate cannot declare the same type name | 🟢 | Project, CLI, modules and entry point |
| `§19` | Multi-crate / workspaces — follow-ups | — | Project, CLI, modules and entry point |
| `§24` | No CLI spelling to switch off a feature | — | Project, CLI, modules and entry point |
| `§1076` | No shared-library output: an Axle library cannot be loaded by a host that loads DLLs (Node addon, Python `ctypes`, a plugin host) | 🟡 | Project, CLI, modules and entry point |
| `§232` | Unified annotation engine (`axle_attr`) — design not built, never taken up | — | Project, CLI, modules and entry point |
| `§8` | SIMD — follow-ups | — | SIMD |
| `§847` | A string keeps an unknown escape as is, and `${` cannot be written literally | 🟢 | Language surface — types, syntax, ergonomics |
| `§852` | Assigning a non-null value does not make the variable non-null (`n = 7;`, `n ??= 7;`) | 🟢 | Language surface — types, syntax, ergonomics |
| `§472` | The findings of review RFC-AXLE-2026-11 (the language surface) | — | Language surface — types, syntax, ergonomics |
| `§548` | No floating ↔ integer scalar reinterpretation (`f32` ↔ `u32`) | — | SIMD |
| `§549` | Manual SIMD: floating lanes have neither square root nor indexed read | — | SIMD |
| `§873` | LICM: `contains_refused_trap` keeps a `_ => {}` on `HirExprKind` | — | SIMD |
| `§874` | Two doors build a `CheckedIntNarrowing` | — | SIMD |
| `§875` | Methods on the value read in `hir_analyses/bounds/range` | — | SIMD |
| `§876` | `HirType::Bounded { .. }` arms added by hand | — | SIMD |
| `§907` | Primary constructor in the class header (`class Point(pub x : i32)`) | 🟡 | Open items consolidated from the audits |
| `§909` | Read-only handle: `Shared<readonly T>` (write through a shared handle is unchecked) | 🟡 | Open items consolidated from the audits |
| `§911` | One copy verb `copy x` for every copyable type (class, array, `Shared`, `string`) | 🟢 | Open items consolidated from the audits |
| `§912` | Rounding family: one name per op (`round`, `floor`, `ceil`, `trunc`) instead of `floorToInt` / `ceilToInt` / `truncToInt` | 🟢 | Open items consolidated from the audits |
| `§913` | `const` as a local binding (`const x : T = v;` inside a body is refused) | 🟢 | Open items consolidated from the audits |
| `§914` | Parser scoria: nested type declarations (E0705), or-pattern bindings (E0001), `>>>=` lexed | 🟢 | Open items consolidated from the audits |
| `§948` | Field and class annotations are parsed and dropped: no ORM, no reflection by annotation | 🟡 | Open items consolidated from the audits |
| `§970` | The concurrency join and channel surface is not built: `TaskGroup`, `Task` combinators, generic `Chan<T>` with sender counting | 🟠 | Open items consolidated from the audits |
| `§971` | No supervisor for a blocking FFI call, no FFI stack switch, no user-level cancellation | 🟠 | Open items consolidated from the audits |
| `§972` | `synchronized (a, b)` is refused; the shipped `Thread` lacks the spec's surface (priority, pin, name) | 🟡 | Open items consolidated from the audits |
| `§980` | Inline LLVM IR block `llvm<T>(…) { … }` inside `unsafe` | 🟠 | Open items consolidated from the audits |
| `§984` | `T[]` aliases on assignment while `T[N]` copies: one rule, or a documented split | 🟡 | Open items consolidated from the audits |
| `§991` | `use` gives a module and a symbol the same syntax; the reader needs the module list to tell them apart | 🟡 | Open items consolidated from the audits |
| `§992` | `Console::println` duplicates the prelude `println` | 🟢 | Open items consolidated from the audits |
| `§993` | Annotation pages do not say what happens when the annotation is left out | 🟢 | Open items consolidated from the audits |
| `§994` | `s.length` counts code points and `s.byteLength` counts bytes: the short word is the surprising one | 🟢 | Open items consolidated from the audits |
| `§995` | File-level `const` is a synonym of `let` at the same level: remove `const` | 🟢 | Open items consolidated from the audits |
| `§996` | `Random`, `Async`, `Float`, `Char`, `Console` are namespaces dressed as classes | 🟡 | Open items consolidated from the audits |
| `§997` | `i64` has no octal rendering, while `i32` has `toHex`, `toBin` and `toOct` | 🟢 | Open items consolidated from the audits |
| `§998` | Collections name the same act differently: `length` property against `size()` method, and `dispose()` meaning a logical clear | 🟡 | Open items consolidated from the audits |
| `§999` | `ArrayList`, `HashMap`, `HashSet` and `Path` need an import in every file, while `Future` is in the prelude | 🟢 | Open items consolidated from the audits |
| `§1000` | Declarative refinement contracts (`@requires`, `@ensures`, `@non_null_when`) checked by the flow engine | 🟠 | Open items consolidated from the audits |
| `§1002` | Type aliases are not transparent: `type UserId = i64;` builds a one-field struct | 🟡 | Open items consolidated from the audits |
| `§1003` | `@derive` is refused on a `struct`, so value types such as `Vec3`, `Mat4` and `Rect` get no derived `equals` | 🟡 | Open items consolidated from the audits |
| `§1004` | Failure channels and mutation return conventions are not one rule: an index fails four ways, and containers return four kinds of result | 🟡 | Open items consolidated from the audits |
| `§1005` | Several grammars say the same thing differently | 🟢 | Open items consolidated from the audits |
| `§1006` | A `use` is valid only while the last segment of its path is unique in the whole library | 🟡 | Open items consolidated from the audits |
| `§1007` | `mut` on several parameters does not promise exclusive writes, while the name reads as Rust's `&mut` | 🟡 | Open items consolidated from the audits |
| `§1008` | `join()` on a valid thread handle raises a checked exception on the happy path | 🟡 | Open items consolidated from the audits |
| `§1009` | `E0001` is used for eight unrelated diagnostics, so no editor or team can cite one | 🟡 | Open items consolidated from the audits |
| `§1010` | Writing to the console has four entry points for one verb, with no rule for choosing | 🟢 | Open items consolidated from the audits |
| `§1014` | `synchronized` on a `Shared<T>` locks the object's identity, not the type | 🟢 | Open items consolidated from the audits |
| `§1039` | No widening multiply (`mulhi`, a 128-bit product) in the language | 🟡 | Open items consolidated from the audits |
| `§1040` | No primitive that builds a string in place | 🟡 | Open items consolidated from the audits |
| `§1041` | `extern "C"` cannot import a C-variadic function | 🟡 | Open items consolidated from the audits |
| `§1042` | No `u16` buffer view for UTF-16 paths | 🟡 | Open items consolidated from the audits |
| `§1043` | A function cannot be compiled for a chosen CPU feature set | 🟡 | Open items consolidated from the audits |
| `§1066` | No `i32` bit-reverse or rotate builtin, no float to integer bit cast, no string to pointer decay | 🟡 | Open items consolidated from the audits |
| `§1067` | A generic `T` cannot require `Hashable`, so `hash_key` cannot be written for `i32` and `i64` in Axle | 🟢 | Open items consolidated from the audits |
| `§1068` | The runtime cannot call Axle code, so its pure logic stays Rust | 🟡 | Open items consolidated from the audits |
| `§1113` | `getUnchecked` has no switch that makes it checked again | 🟡 | Requested by `ludax` |
| `§1127` | `getUnchecked` is reserved at both ends, so a library cannot re-export it for use in an expression | 🟡 | Requested by `ludax` |
| `§1128` | `Mem` has no element-typed views of its own blocks | 🟢 | Requested by `ludax` |
| `§1132` | `as` truncates, wraps or saturates, while `T::from`, `T::clamp` and `T::exact` already name the lossy case | 🟡 | Syntax review of the design branch |
| `§1133` | Starting an OS thread that nobody joins, and joining several, have no written spelling | 🟡 | Syntax review of the design branch |
| `§1134` | The low-level surface stops at `ptr<T>`: no layout annotation, no alignment annotation, no masked value type | 🟢 | Syntax review of the design branch |
| `§1154` | No float mode for a whole package: `strict` is written function by function | 🟠 | Requested by `cubecore` |
| `§1155` | A panic in one task ends the whole process: nothing contains it | 🟠 | Requested by `cubecore` |
| `§1156` | `ServerSocket` listens on loopback only: no Axle program can serve another machine | 🟠 | Requested by `cubecore` |
| `§1157` | TLS is client-only: no server side, no client certificate, no private authority | 🟠 | Requested by `cubecore` |
| `§1158` | No UDP socket | 🟡 | Requested by `cubecore` |
| `§1159` | `std/crypto` does not exist: no SHA, HMAC, AES, secure random or big integers | 🟡 | Requested by `cubecore` |
| `§1162` | A top-level constant cannot be an array, nor two constant strings joined | 🟡 | Requested by `cubecore` |
| `§1196` | No carry-less multiply, and no way for a program to ask what the processor has | 🟡 | Requested by `cubecore` |
| `§1197` | `shuffle` takes only a constant mask: no byte permutation chosen at run time | 🟡 | Requested by `cubecore` |

---

## Language surface — types, syntax, ergonomics

What the language cannot yet express, or expresses badly: missing constructs, two-sided rules, surprising defaults. Each entry says what the parser or sema refuses today, with which diagnostic.

### §867 — No copy nor growth of a generic `T[]`: each container redoes it by hand, element by element 🟡

```axle
fn grow(mut self) : void {
    let bigger : T[] = new T[(self.room * 2) as i64];
    for (i of 0..self.used) { bigger[i as i64] = self.items[i as i64]; }
    self.items = bigger;
}
```

**Today**: nothing copies a range of one `T[]` into another, nor enlarges it. The stdlib has only
`bytesCopy` (bytes) and `libc_memcpy` on a `ptr`. ludax counts about twenty growth loops
in its engine and 145 in its programs, plus a growth redone per owner
(`image_assets.axle`, `scene_assets.axle`, `vfs.axle`, `voxel/world/store.axle`, `region.axle`,
`stardrift/sim/pool.axle`…); `vec.axle:183-186` notes that no `memcpy` is possible for a generic `T[]`.

**Target**: a range copy and a growth on `T[]`, aware of the ownership of the elements
(a `memcpy` for plain data, a transfer for strings, objects or `Shared<T>`,
with no double release and no leak), decided in sema by the element type as `drop_insertion`
already decides the release of an array. The exact form (a method on `T[]`, a stdlib function) is
to be proposed: it is a new surface.
**Where**: `crates/5-stdlib/axle_stdlib/axle/core/`, `hir_passes/memory/drop_insertion/elements/`.
**Guard**: one sample per element family (number, simple struct, `string`, object, `Shared<T>`) that
grows several times, balanced at `-O 0`.
**Size**: M. **Severity**: 🟡 (duplicated code and slow copies, not a wrong binary).

### §868 — A generic that is valid for a value is refused (E0513) when instantiated with a class 🟢

```axle
class Vec<T> {
    items : T[];
    pub fn getOr(self, i : i32, fallback : T) : T {
        if (i < 0 || i >= self.used) { return fallback; }   // E0513 for Vec<Node>
        return self.items[i as i64];                          // accepted
    }
}
```

**Repro**: `new Vec<Node>()` then a call to `getOr` → E0513 « Borrowed reference 'fallback' may not
escape its owner ». `Vec<i32>` compiles. Reported by ludax (`Vec<LuxCache>`, handbook
`render/12-lux-layers.md:144`).

**Why**: returning a borrowed parameter is refused for an object (a second-class reference
does not leave the call); the generic is checked only at instantiation, so the library author sees the
error only at the user's site, on a line they did not write. Returning an element of the array (`self.items[i]`) passes, however.
**Lead**: the rule stays; the message names the instantiation (`Vec<Node>`) and proposes the forms that
work for every `T` (`get(i) : T | null` then `??` at the caller). In the longer term, check a
generic body against its bounds at the declaration.
**Guard**: a `compile_fail` that requires the name of the instantiation in the message.
**Severity**: 🟢.

### §866 — D2 « A+ »: what remains after `extends`, `impl Trait for X` and `E::from` 🟠

Decided on 2026-11-26 (record `2026-11-23-syntax-review-v0.23.md`, section D2). Built:
`extends` and `:` = implements, `enum E as T`, `impl Trait for X` at module level with the orphan rule
(E0800) and ordinary methods, `E::from(raw) : E | null`, the qualified call
`Trait::m(v)` and E0785 at the call site, `fn Trait::m` in a type body (E0801, E0802).

```axle
impl Source<i32> for i64 { … }             // generic trait
@derive(Eq) struct P { … }                 // declared `: Eq` conformance
geo::Shape::v(c)                           // module-qualified call
```

**Today**: a generic trait is refused in an `impl` block (E0780); a trait is named by its bare name in `Trait::m(v)` (not `geo::Shape::m(v)`), and
`fn geo::Shape::v` is matched to the trait by its last segment, so two `Shape` traits from two
crates implemented by one class are not told apart. A `fn Shape::v` member of
a generic class instance is found only if the function name begins with that of the type
(`trait_named_member`), which no sample checks.

**Target, in batches**:
1. Generic traits in `impl … for` (E0780 falls), and the full module path in
   `geo::Shape::m(v)` as in `fn geo::Shape::v`.
2. Phase 2: a local trait for a class of another crate (dispatch table beside the vtable),
   E0784 falls for it.
3. Migration by `axle fix` (§865).

**Where**: `crates/2-sema/axle_sema_lowering/src/hir_builder/type_def/trait_impl.rs`,
`crates/2-sema/axle_sema_lowering/src/hir_builder/stdlib_class/instantiate/bounds.rs` (`satisfies`), `crates/1-frontend/axle_parser/src/declarations/derive/`,
`crates/2-sema/axle_sema_lowering/src/hir_builder/expr/dispatch/calls/traits/trait_qualified.rs`,
`crates/0-base/axle_hir/src/program/query/traits/trait_slot.rs`.
**Docs**: `docs/internal/language/traits-and-generics.md`, `classes-and-structs.md`, the tour.
**Guard**: `impl … for` of a generic trait, a bound without a written conformance refused, two
`Shape` from two crates served by one class.
**Size**: L. **Depends on**: §860, §865.

### §869 — `if` is not an expression (D11, decided) 🟡

Decided on 2026-11-27: D11 of the record `2026-11-23-syntax-review-v0.23.md`. The ternary `?:`
(`ExpressionKind::Ternary`) is the only conditional form that yields a value, and the user
does not want this syntax.

```axle
let level = if (lum > 0.5) { 7 } else { 3 };   // E0001 / parses today
let level = lum > 0.5 ? 7 : 3;                 // the only accepted form
```

**Target**: an `if` expression, a block yields its last expression (as a `match` arm in block form
already does), then removal of the ternary with a hint, migrated by `axle fix` (§865).
**Where**: `crates/0-base/axle_ast/src/statement.rs`, `crates/0-base/axle_ast/src/expression/mod.rs`
(`Ternary`), `crates/1-frontend/axle_parser/src/expressions/infix.rs`,
`crates/2-sema/axle_sema_lowering/src/hir_builder/expr/ctrl/match_expr/mod.rs` (the block that already yields).
**Guard**: a `compile_pass` that binds an `if` to a `let`, a `compile_fail` for an `if` without
`else` in value position.
**Size**: M.

### §870 — `Trait::m(s)` consumes a struct 🟢

The qualified call puts a struct in a box of the trait, and the box takes the value: the struct is
consumed whereas a method call only reads it.

```axle
let tile = Tile { side: 2 };
let a = Shape::v(tile);
let b = Score::v(tile);   // E0501 : `tile` consumed by an `own` argument
```

**Target**: a qualified call on a value calls the body of the type directly, as
`bound_dispatch` does for a bound, without a box.
**Where**: `crates/2-sema/axle_sema_lowering/src/hir_builder/expr/dispatch/calls/traits/trait_qualified.rs`.
**Guard**: two qualified calls on the same struct in a `compile_pass`.
**Size**: S.

### §77. No operator overloading 🔴

No `operator` keyword in the lexer nor the parser, and no trace of the
question in `docs/internal/` nor in the CHANGELOG — neither a reasoned refusal nor a plan.
A `Vec3` remains with named methods.

**What blocks**: `§5.12` — overload resolution **detects no
ambiguity**. Delivering overloading on top of it would give silently misresolved calls, which is strictly worse than its absence. Closing `§5.12` is the prerequisite, whatever the form retained (by trait, consistent with the
declared-trait conformance already in place; or an `operator +` member reserved for
value `struct`, a minimal and opt-in scope).

**Where**: `crates/1-frontend/axle_lexer` (no `operator` keyword),
`crates/2-sema/axle_sema_lowering/src/hir_builder/expr/binary/arith.rs` (`check`, refusal of the
non-numeric operands), `crates/2-sema/axle_sema_core/src/error/msg/arith.rs`
(`arithmetic_non_numeric`).
**Docs**: no page of `docs/internal/` treats the subject (neither refusal nor plan).
**Repro**: two values of a user class `a + b` → `arithmetic_non_numeric`
(E0001); no overloading path is attempted.
**What blocks**: `§5.12` (overload resolution detects no
ambiguity); closing `§5.12` is the prerequisite, whatever the form retained.
**Guard**: a `compile_fail` on `a + b` between two user classes, to keep until overloading is delivered.
**Size**: L (syntax, resolution, lowering of operator calls).
**Severity**: 🔴 (a natural spelling is refused with no path for the intent).
**Depends on**: `§5.12`.

### §78. A payload enum cannot carry another one 🔴

`enum_payload_unsupported` is an **E0001**
(`crates/2-sema/axle_sema_core/src/error/msg/flow.rs`): « a scalar, a payload-free
`enum`, `string`, owning object, `Shared`/`Weak` reference, or dynamic array
payload is supported … a tuple, vector, or payload-bearing `enum` is not ».

**What blocks**: the representation. The tagged union is **inline**,
sized to the largest variant (`docs/internal/memory/README.md`) — a recursive
payload therefore has no size. Three outcomes, and two of them
touch a promise of the memory model: indirection for the nested case (puts a `malloc` where the model promises an inline union); remaining refused but saying it
better (a dedicated code that names the inline sizing and the workaround
`Shared<Inner>`, already admitted in payload); recursive inline union with a depth ceiling (keeps the property « never the heap », costs a size analysis and a recursion
diagnostic).

**Where**: `crates/2-sema/axle_sema_passes/src/hir_checks/types/enum_payload.rs` (refusal),
`crates/2-sema/axle_sema_core/src/error/msg/flow.rs` (`enum_payload_unsupported`, E0001),
`crates/3-codegen/axle_codegen_lowering/src/types/decl_types.rs` (`enum_body`,
inline union sized to the largest variant).
**Docs**: `docs/internal/codegen/types/type-mapping.md` («Enum representation»),
`docs/internal/memory/README.md`, `docs/public/language/enums.md` («Data-carrying variants»).
**Repro**: `enum Inner { A(i32) }` then `enum Outer { B(Inner) }` → E0001
`enum_payload_unsupported` (the payload-enum variant is not admitted).
**What blocks**: the representation — an inline union cannot contain
itself. Choice: indirection (contradicts the « inline union » promise),
a better-named diagnostic (workaround `Shared<Inner>`), or a bounded recursive inline
union (size analysis and recursion diagnostic).
**Guard**: the `compile_fail` on `Outer { B(Inner) }` must stay red as long as the
representation is not chosen; > **To reconfirm:** no sample of `tests/samples/` covers this refusal (search
by pattern, not exhaustive); to add if absent.
**Size**: M (named diagnostic) to L (recursive union).
**Severity**: 🔴 (refusal without a diagnostic of the intent; only `Shared<Inner>` works around it).
**Depends on**: none.

### §38 — A `static` field is a constant, not yet mutable storage 🟡

`static MAX : i32 = 42;` in a class is registered as `HirGlobal` under the key
`Class::MAX` and read by `Class::MAX`. A `HirGlobal` is **materialised at the
use site** (`expr/leaves/globals.rs`), so the field is a class constant:
`Class::MAX = 7` has no form.

What is missing for mutability, measured and not estimated:

1. `HirGlobal` gains `mutable: bool`. `false` keeps the current path exactly, so
   the global `const`s and the `static readonly` do not move.
2. `HirLValue` gains `Global(GlobalId)` — it has no variant to write
   into a global. **Real cost: 4 exhaustiveness sites**, all in `axle_hir`
   (`query/locals/local_collect.rs`, `visitor/visit.rs`, `visitor/visit_mut.rs`, plus
   the import). The 42 files that mention `HirLValue` already have a natural
   arm; only these four must decide.
3. Codegen: define the global as addressable (`get_or_create_internal_global`), the
   read becomes a load, `HirLValue::Global` gives the address to the store.

**And the trap, which is only visible when one looks for it.** `licm::invariance`'s
`ExternalCheck` (`operands_all_external`) has a `_ => {}` arm: a global read
passes there as **invariant**. With a mutable global, LICM would hoist
`Class::counter` out of a loop that writes it — a silent miscompile, in valid
IR. CSE raises the same question. The safe rule is that a read of a *mutable*
global is never invariant nor CSE-able: it costs only an optimisation
on a rare construct, and it cannot be wrong.

**Second risk to check before writing the codegen**:
`get_or_create_internal_global` yields a global **per module**. At `-O ≥ 1` with
several codegen units, the site that reads and the one that writes would address
two memories, in valid IR and without a diagnostic. To check on `--emit=llvm`
of a two-unit program; if the risk is real, the linkage must be
external with a mangled name per class.

**Concurrency**: no synchronisation will be inserted — JS semantics.
`synchronized` is the tool, and it would be the only shared mutable state of the language,
in a model built on the single owner. This is said in the docs at the same
place as the feature.

**Where**: `crates/2-sema/axle_sema_lowering/src/hir_builder/pre_passes/class_statics.rs`
(registration), `crates/3-codegen/axle_codegen_lowering/src/expr/leaves/globals.rs`
(materialisation), `crates/2-sema/axle_sema_passes/src/hir_passes/loops/licm/invariance.rs`
(`ExternalCheck`, `_ => {}` arm line 289), `crates/0-base/axle_hir/src/program/model/type_defs/type_def.rs`
(`HirGlobal`).
**Docs**: `docs/internal/language/` (the page on classes and statics); `docs/internal/codegen/`
for the materialisation of globals.
**Repro**: `class C { static MAX : i32 = 42; }` then `C::MAX = 7;`: no write form
exists in the HIR (`HirLValue` has no `Global` variant).
**What blocks**: adding `mutable` to `HirGlobal`, `HirLValue::Global`
(four exhaustiveness sites in `axle_hir`) and the addressable storage on the
codegen side; the LICM/CSE rule (a read of a mutable global is never
invariant) must come in with the storage, not after.
**Guard**: a `compile_pass` that writes then re-reads `C::MAX` and a `compile_fail`
that keeps a write to `static readonly` refused; a LICM test red without the
rule « mutable global not invariant ».
**Size**: M.
**Severity**: 🟡 (the language cannot express a class counter).
**Depends on**: none beyond §3.2 for writing into a tail block, not required here.

---

### §70. `ptr<T>` is not a first-class type 🟡

Two gaps, one type, and they hold together.

- **No auto-dereference.** `HirType::peel_class_id`
  (`crates/0-base/axle_hir_core/src/ty/wrappers/peel.rs`) stops at `HirType::Ptr` — its test
  `test_peel_class_id_stops_at_a_pointer` says so — and `resolve_field_or_error`
  (`crates/2-sema/axle_sema_lowering/src/hir_builder/expr/access_grp/access.rs`) calls it,
  so `p.champ` is an **E0016**. `(*p).champ` is mandatory. On the write side,
  `field_access_lvalue` (`crates/2-sema/axle_sema_lowering/src/hir_builder/expr/access_grp/lvalue.rs`)
  already gates `unsafe` (E0707) then fails on the same peel.
- **No `p + n`.** `p[i]` is delivered (`HirType::peel_indexable` peels
  `Ptr(Some(inner))`, read **and** write); producing an offset pointer to store
  or to pass is not — `hir_builder/expr/binary/arith.rs` has no
  `HirType::Ptr` arm, so **E0001**.

**What blocks**: two decisions not taken, not missing code.

1. *Is `p.champ` sugar for `(*p).champ`?* The peel is technically enough,
   and the existing E0707 gate already covers the write. But accepting the sugar
   removes the property « every dereference is visible » — which is written
   nowhere today (`docs/internal/memory/philosophy.md` speaks of the `unsafe`
   gate, not of the visibility of the star). The sugar is admissible **on the
   condition of writing** that it is the `unsafe` that makes the dereference
   visible, not the asterisk.
2. *Which arithmetic?* `p + n` scaled by `sizeof(T)` means that two neighbouring integer
   operands no longer share the same unit; `p.offset(n)` /
   `p.byteOffset(n)` put the unit in the name without new grammar.

**And the question that both carry**: a `ptr<T>` is **opaque** to the proof
passes (`relational`, `bounds`). Every byte addressed by pointer arithmetic leaves the proven
domain, so widening the pointer surface narrows
what the compiler knows. To answer before the syntax is set, not after.

**Where**: `crates/0-base/axle_hir_core/src/ty/wrappers/peel.rs` (`peel_class_id`),
`crates/2-sema/axle_sema_lowering/src/hir_builder/expr/access_grp/access.rs`
(`resolve_field_or_error`), `crates/2-sema/axle_sema_lowering/src/hir_builder/expr/access_grp/lvalue.rs`
(`field_access_lvalue`, E0707 gate), `crates/2-sema/axle_sema_lowering/src/hir_builder/expr/binary/arith.rs`
(no `HirType::Ptr` arm).
**Docs**: `docs/internal/memory/philosophy.md` («Raw pointers are confined»),
`docs/internal/sema/checks/unsafe-gate.md`.
**Repro**: `let p : ptr<i32> = …; p.champ` → E0016; `p + 1` → E0001.
**What blocks**: two language decisions not taken (the sugar `p.champ` for
`(*p).champ`; the form of arithmetic, `p.offset(n)` / `p.byteOffset(n)` rather
than a `+`), and the question of opacity to the proof passes (`relational`,
`bounds`) to settle before the syntax.
**Guard**: a `compile_fail` for `p + 1` (E0001 today) and a test of
`peel_class_id` (`test_peel_class_id_stops_at_a_pointer`) that must change with the
decision.
**Size**: M (decision first, then sema + codegen).
**Severity**: 🟡.
**Depends on**: none.

### §71. No block carries a value, so `unsafe` is not an expression 🟡

`Token::Unsafe` is only handled in `parse_statement`
(`crates/1-frontend/axle_parser/src/statements/mod.rs`) → `StatementKind::Unsafe`,
so `let h = unsafe { … };` is an *unexpected 'unsafe' in expression position*.
And there is no `unsafe fn` either: no `is_unsafe` in `axle_ast` nor
in `axle_parser`, `unsafe_depth` is carried only by
`StatementKind::Unsafe` via `LowerCtx::with_unsafe`
(`docs/internal/sema/checks/unsafe-gate.md`).

The cause is shared with the absence of an `if` expression: **the grammar has no
block that carries a value**. The ternary (`ExpressionKind::Ternary`) covers the
scalar case and has existed for a long time; what is missing is a block whose tail
is the value.

**What blocks**: the ownership of the tail value. A block expression requires
`drop_insertion` to know that a *tail-store* transfers ownership — this is the hole
already named "value-position block tail store" in `§3.2`, and it is that which is
the workstream, not the parser. The scope is decided together with it: `unsafe`
alone is narrow and leaves a grammar asymmetry to explain forever; `if` / `match` /
`unsafe` together is coherent and touches destructor insertion.

**Where**: `crates/1-frontend/axle_parser/src/statements/mod.rs` (`Token::Unsafe`,
the only entry point), `crates/1-frontend/axle_parser/src/parser/recovery.rs`
(synchronisation set).
**Docs**: `docs/internal/sema/checks/unsafe-gate.md`; `docs/internal/language/`
for the grammar of blocks.
**Repro**: `let h = unsafe { 1 };` → "unexpected 'unsafe' in expression position".
**What blocks**: the ownership of the tail value (`drop_insertion` must know that a
tail-store transfers ownership), hence the workstream of §3.2, plus the parser itself.
**Guard**: a `compile_pass` `let h = unsafe { … };` once the grammar is open, and a
`compile_fail` on the same form for as long as it is refused.
**Size**: L (grammar and destructor insertion).
**Severity**: 🟡.
**Depends on**: §3.2 (tail-store), to be handled with a value-carrying `if` / `match` block.

### §72. A call to an `extern "C"` function is not an unsafe operation 🟡

`extern "C" fn abs(...)` called outside `unsafe` compiles: no gate in
`hir_builder/expr/dispatch/calls/path/free_function.rs`.
`docs/internal/memory/philosophy.md` lists what is gated — dereference of
`ptr<T>`, cast `i64 ↔ ptr<T>` — and the foreign call is not in that list. It is a
**silence, not a decision**.

And one page contradicts it head-on:
`docs/internal/language/interop-and-crates.md` states that the raw pointer surface
"stays confined and grep-exhaustive". An ungated `extern "C"` call makes that
sentence false, and it is the sentence cited by the "unsafe: OS edge only" badge.

**What blocks**: gating the foreign call is a break across **all** of the `.axle`
corpus, stdlib included, which calls libc everywhere — so a migration and a warning
come first, not a flip. Three outcomes, to be decided as one single question:
(a) the full Rust model, where `unsafe fn` obliges the caller and every foreign call
is unsafe, and the promise becomes true again; (b) `unsafe fn` as a body-only marker,
with no obligation at the call — it removes indentation levels and leaves the model
pierced; (c) the status quo, but we **write** in `philosophy.md` that the foreign
call is deliberately outside the gate.

A corollary not to mistake for a bug: `unsafe_depth` lives on `FunctionCtx` and is
not propagated to callers — this is documented and intended
(`docs/internal/sema/checks/unsafe-gate.md`).

**Where**: `crates/2-sema/axle_sema_lowering/src/hir_builder/expr/dispatch/calls/path/free_function.rs`
(no gate on the foreign call), `crates/5-stdlib/axle_stdlib/axle/ffi/README.md`
(documented libc/libm surface).
**Docs**: `docs/internal/memory/philosophy.md` (list of gated operations),
`docs/internal/language/interop-and-crates.md` ("stays confined and grep-exhaustive"),
`docs/internal/sema/checks/unsafe-gate.md`.
**Repro**: `extern "C" fn abs(x : i32) : i32;` then `abs(-1);` outside `unsafe` compiles.
**What blocks**: gating the foreign call breaks the whole `.axle` corpus, stdlib
included; a migration and a warning are needed before the switch.
Decision to take: (a) `unsafe fn` with an obligation at the call, (b) `unsafe fn`
as a body-only marker, (c) the status quo written in `philosophy.md`.
**Guard**: a `compile_fail` on the call outside `unsafe` once the decision is taken;
in the meantime, the `philosophy.md` page must state the option retained.
**Size**: M (decision, then migration of the stdlib).
**Severity**: 🟡 (the "OS edge only" promise is false as it stands).
**Depends on**: none.

### §79. No directory visibility and no port visibility 🟡

No `pub(dir)` / `pub(port)` spelling exists: the rule "no portable file names a
port" is held by a library script, not by the compiler.

**What blocks**: this is not an addition, it is a **reversal**.
`docs/internal/overview/ports.md` explicitly places the invariant on the library side,
with its argument. Reopening it requires writing why this position changes, not only
adding a syntax. The intermediate outcome — an `axle ports --check` that verifies the
property without any new visibility syntax — contradicts nothing and ships on its own.

**Where**: `crates/6-tools/axle_cli/src/commands/ports.rs` (`ports` subcommand),
`crates/6-tools/axle_cli/tests/integration/ports.rs` (rule R4: a portable file
shadowed by a port).
**Docs**: `docs/internal/overview/ports.md` ("What the rule does not do"),
`docs/public/getting-started/projects.md` ("Code that differs by operating system").
**Repro**: a file `src/platform/sys_name.axle` and a `win32` port at the same path →
R4 rejection (test `test_a_portable_module_shadowed_by_a_port_is_rejected`).
**What blocks**: the design position (the invariant is on the library side,
`ports.md`); the reversal must be argued before the syntax. No `--check` subcommand
is found in `axle_cli` (search for `ports --check` is empty).
**Guard**: the R4 test above (red if the rule is removed); a shipped
`axle ports --check` would have a rejected and an accepted fixture in
`tools/watchdogs/fixtures/`.
**Size**: S for `axle ports --check`; M for `pub(port)`.
**Severity**: 🟡.
**Depends on**: none.

---

*Language decisions pending: none is a defect of the compiler; each one changes what a program is allowed to write, and is settled by a `compile_fail` that fixes the answer.*

### §0.07 — Narrowing casts — what the proof does not reach yet 🟡

`as` is refused when sema proves that no value of the target's width is the
operand (`type_ops::report_provable_truncation`). One shape it cannot reach:

- **An unprovable narrowing is silent, and that is the deliberate half.**
  `(c - first) as i8` with `first` unbounded truncates: refusing it would
  reject every masked and bounded narrowing. The opt-in is
  `narrowChecked<T>(x)`, which traps instead. What is still missing is the
  *warning* — a way to be told which `as` in a file the compiler could not
  prove, without changing any of them. Sema has no warning channel
  (`SemanticError` is always an error; the `W0xxx` codes in
  `axle_diagnostics` have no producer), so that is the work: a severity on
  the diagnostic, a CLI flag to raise it, and a decision about which
  unprovable narrowings are worth naming. Shares its mechanism with §75.

**Where**: `crates/2-sema/axle_sema_lowering/src/hir_builder/expr/coerce/type_ops.rs` (`report_provable_truncation`),
`crates/0-base/axle_diagnostics` (no `W0xxx` producer).
**Docs**: `docs/internal/sema/` (page on numeric conversions).
**Repro**: `(c - first) as i8` with `first` unbounded: no diagnostic, silent truncation;
`narrowChecked<i8>(c - first)` is the option that traps.
**What blocks**: no warning channel in `SemanticError` (always an error); it needs a
severity on the diagnostic, a CLI flag, and the decision of which truncations are
worth naming.
**Guard**: a test that checks an unproven `as` produces the warning and that no error
is raised (the code does not change).
**Size**: M.
**Severity**: 🟡.
**Depends on**: §75 (same mechanism).

### §83 — A trait-typed field carries no ownership 🟡

`source : own InputStream` parses, but the qualifier is lost at lowering: the
parser folds `own` and `shared` onto the single boolean `StructField.is_shared`
(`axle_parser/src/declarations/structs/class.rs`), and `type_def::lower_field`
reads neither of them — it builds `HirField { name, ty, span,
visibility }`. The dangerous case is refused rather than miscompiled: a field
whose trait has a real class declarer is rejected by
`hir_checks::trait_field_gate` (E0709), a field with no declarer by E0605, and
a boxed-value field (§5.11.5) is allowed — memory-safe, conservative leak — and
`compile_pass/oop/primitive_to_trait_value_escaping.axle` is the guard of this last
partition.

**Remaining work** — the owned / borrowed field slice that unblocks
`BufferedInputStream` / `BufferedOutputStream` (§11.2):
(1) AST/parser: carry a three-valued ownership on the field (`own` / plain borrow /
`shared`); (2) sema `lower_field`: wrap the field's type by tier (`own`→`HeapOwned(User(trait))`,
`shared`→`HeapShared(...)`, plain→`Borrow(...)`), so that the existing
field-pointer / refcount / drop machinery transcribes it; (3) hook
`calls::traits::trait_box::try_box_coercion` at the field store site
(`expr/assignment/mod.rs::assign`, between the lowering of the rhs and
`check_assignable`, mirror of `var_decl.rs`); (4) the single-free of an `own` field
requires the **deferred owned trait representation** (freeing a
`HeapOwned(User(trait))` requires a destructor dispatched by RTTI — the same hole
that §5.11.5 defers), so the borrowed-view slice (leak accepted, memory-safe) goes
first and the owning slice follows.

**The "array slot" face of the same hole, observed on a real program**
(Voxel build `-O2`, 34.7 MB — the chain is `Game.backend : RenderBackend[]` →
`Renderer.backends : GpuBackend[]` → `SoftBackend.meshes : Mesh[]`): a fresh value
stored in a slot of a `Trait[]` is **abandoned**. The classification of a trait
element goes through `peel_class_id`, obtains the id of the *trait*, finds no
registered destructor and falls back to `ArrayElementCleanup::None`: the array's
buffer is freed, its elements are not.
The symptom is more precise than "the dtor is missing" and reads in the linked IR:
**the
`__dtor` of the class is synthesised then dropped by DCE**, for lack of a single
call site — `grep Mesh___dtor` = 0 whereas `MeshBuilder_toMesh` and `Mesh_vertex`
are present and the class owns two dynamic arrays. Two neighbours in the same crate,
with no explicit `drop()`, do have their `__dtor`: the synthesis runs, it is the call
that does not exist.

*Proposed guard*: an IR gate — "every class of `owns_heap` with at least one reachable
construction site has a dtor definition or a call site". A `compile_pass` sample can
reproduce the shape (`let xs : Boxed[] =
new Boxed[1]; xs[0] = new Holder();`)
but **cannot carry
`// ALLOC_BALANCED` before the feature exists**: the gap is real,
and a red marker would break the sweep. Its place is `tests/samples/pending_features/`,
or the incremental sample that lands with the feature. Meanwhile, `std/io` keeps its
file-only text wrappers (`BufferedReader` /
`BufferedWriter` / `PrintWriter` over a
`FileInputStream` /
`FileOutputStream`, handle theft).

**Where**: `crates/1-frontend/axle_parser/src/declarations/structs/class.rs`
(`is_shared`), `crates/2-sema/axle_sema_lowering/src/hir_builder/type_def/mod.rs`
(`lower_field`), `crates/2-sema/axle_sema_lowering/src/hir_builder/expr/dispatch/calls/traits/trait_box/mod.rs`
(`try_box_coercion`, not hooked to the field store), `crates/2-sema/axle_sema_passes/src/hir_checks/`
(`trait_field_gate`, E0709).
**Docs**: `docs/internal/sema/` (trait typing), `docs/internal/memory/` (field ownership).
**Repro**: `source : own InputStream` parses; the qualifier is lost at lowering.
A field whose trait has a class declarer → E0709; with no declarer → E0605.
**What blocks**: the three-valued ownership exists neither in the AST nor in
`lower_field`; the owning slice requires a destructor dispatched by RTTI for
`HeapOwned(User(trait))`, so the borrowed slice (leak accepted) goes first.
On the `Trait[]` array: the synthesised `__dtor` is dropped by DCE for lack of a
call; the proposed guard is the IR gate described above.
**Guard**: `compile_pass/oop/primitive_to_trait_value_escaping.axle` (existing); the
proposed IR gate for `owns_heap` classes; a `compile_pass` of `Boxed[]` placed in
`tests/samples/pending_features/`, without a `// ALLOC_BALANCED` marker.
**Size**: L (AST, lowering, RTTI teardown).
**Severity**: 🟡 (silent leak on a trait array; clean refusal elsewhere).
**Depends on**: `§11.2` (BufferedInputStream), `§5.11.5` (boxed value).

### §84 — Enum modernisation: what still blocks 🟡

The `enum as <int>` cast and the façade pattern (delivered for `LogLevel`) cleanly
modernise a module with native functions, but two cases remain blocked:

- **Enum-typed builder method on a native handle class** (e.g.
  `HttpRequest.setMethod(HttpMethod)`). The discriminant on the synthesis side is
  settled: `stdlib_class::synthesize` chooses "regular heap vs native `i64` handle"
  on the **native instance surface** of the class
  (`declares_native_instance_method` — any `extern "C" fn m(self, …)`), which is the
  ABI of the receiver handle itself and stays stable when a façade is added. What
  still blocks `HttpMethod` is a layer lower: the façade body is compiled into
  `stdlib.bc` by the stdlib build, where the class is declared locally and `self` is
  a struct pointer — whereas the user caller passes the `i64` handle. Unblocking
  requires the lowering on the declaration side (`hir_builder::type_def::class`) to
  stamp the same verdict, so that the façade body compiles with the handle receiver.
  This touches every class carrying an `extern "C" fn`, user classes included — an
  @arch decision, not a local fix.
- **DayOfWeek** (datetime) deferred — low value against the seven-branch int→enum
  façade plus the renaming of the native shims.
- **Module-qualified variant path** (`fs::SeekOrigin::END`, where the namespace is
  `fs::SeekOrigin` and not a bare or imported `SeekOrigin`): unresolved —
  `scoped_path` (`hir_builder/expr/leaves/scoped_path.rs`) refuses it with a
  diagnostic that names the form. Workaround: `use …::SeekOrigin;` then the bare
  `SeekOrigin::END`.

**Where**: `crates/2-sema/axle_sema_lowering/src/hir_builder/type_def/class.rs` (local
declaration of the class, façade side), `crates/2-sema/axle_sema_lowering/src/hir_builder/expr/leaves/scoped_path.rs`
(refusal of the module-qualified path), `crates/2-sema/axle_sema_lowering/src/hir_builder/stdlib_class/synthesize.rs`
(heap / `i64` handle choice, via `handle_verdict.rs`).
**Docs**: `docs/internal/stdlib/` (façades and handle classes), `docs/internal/sema/` (class lowering).
**Repro**: `fs::SeekOrigin::END` → diagnostic from `scoped_path`; `use fs::SeekOrigin;`
then `SeekOrigin::END` compiles. `HttpRequest.setMethod(HttpMethod)` remains blocked.
**What blocks**: the façade body is compiled into `stdlib.bc` where `self` is a struct
pointer, whereas the caller passes the `i64` handle; the verdict must be stamped on the
declaration side (@arch decision, touches every class carrying an `extern "C" fn`).
`DayOfWeek` is deferred for low value.
**Guard**: a `compile_pass` for the form `use … ; Enum::VARIANT`; a `compile_fail` on
`fs::SeekOrigin::END` for as long as the module-qualified path is not resolved.
**Size**: M (qualified path); L (builder method on a native handle).
**Severity**: 🟡.
**Depends on**: none.

### 253. No default parameter value 🟡

`Parameter` carries `{ name, param_type, ownership, span, noalias }` — **no
default-value field**, and the parser has no branch to read one
(`crates/0-base/axle_ast/src/declaration/function.rs:176`). The whole stdlib
compensates with **name families** — `appendI32` / `appendI64` / `appendF64` /
`appendBool`, `substring` / `substringFrom`, `nextLine` / `nextI32` / `nextI64` — and
the consumer with the *options record* pattern, which is good but **imposed**:
without parameter defaults, a class that wants a second construction path goes
through a `static fn` — **constructor** overloading, on the other hand, is delivered.

**What blocks**: nothing structural. The field is to be added to `Parameter`, the
filling rule is the one that already exists for `struct` defaults (**constant expression**, E0760), and named arguments (E0745) already provide the argument →
parameter binding. The point to settle is the **evaluation
order** when a default
follows a named argument.

**Guard**: a `compile_pass` on `fn f(x : i32, scale : f64 = 1.0)` called the three
ways (full positional, truncated, named), and a `compile_fail` on a non-constant
default, aligned on E0760.

**Where**: `crates/0-base/axle_ast/src/declaration/function.rs` (`Parameter`, without a
default field), `crates/1-frontend/axle_parser/src/` (reading of parameters),
`crates/2-sema/axle_sema_core/src/error/msg/oop.rs` (`struct_field_default_not_constant`,
E0760, to be reused), named arguments E0745 in
`crates/2-sema/axle_sema_core/src/error/msg/access.rs`.
**Docs**: `docs/internal/language/` (functions and parameters); `docs/internal/errors/codes/` (E0745, E0760).
**Repro**: `fn f(x : i32, scale : f64 = 1.0)` — the parameter has no default value in
the AST (verified finding: `Parameter` has only `name`, `param_type`, `ownership`,
`span`, `noalias`).
**What blocks**: nothing structural; the point to settle is the evaluation order of a
default that follows a named argument.
**Size**: M.
**Severity**: medium (the stdlib pays in duplicated names).
**Depends on**: §302 (surface ergonomics), §15.5.

### 112. A `match` pattern covers neither a tuple nor a float literal 🟢

> **Decided (API review 2026-11)**: the **tuple** pattern is required
> (`match (x, y) { (0, 0) => …, (_, 0) => …, … }`). The coverage rule for a product
> remains the blocker; the float stays out of scope.

`axle_ast::pattern::Pattern` carries seven forms — `Variant`, `Literal`,
`Binding`, `Wildcard`, `Or`, `Range`, `Struct` — and neither an N-field product nor a
float is among them. A tuple pattern therefore falls into the `_` arm of
`pattern_lower.rs`, a float into the `AstKind::FloatLiteral` arm just above it, and
both come out as `HirPattern::Unsupported`: the message is that of
`NON_LITERAL_EXPR` in the first case, which names the wrong cause.

It is not parsing that blocks, it is semantics, and each of the two halves has a
named obstacle:

- **Float** — the interpretation. `-0.0 == 0.0` is true and `NaN == NaN` is false, so
  `match x { 0.0 => … }` means nothing as long as the question "which equality" is not
  settled. The stdlib already settles it in two incompatible ways: `sortKey` and
  `compare` do not put `-0.0` and `+0.0` on the same side. A float pattern would force
  one answer onto the surface, where the optimisation catalogue explicitly refused to
  do so for sorting.
- **Tuple** — exhaustiveness. `TupleShape` exists and carries the arity and the labels
  (`stmt/destructure.rs`), so element-by-element descent is within reach; what is
  missing is the coverage rule for a product with labels, and it is not local:
  `HirPattern::EnumVariant` counts for coverage only per variant, and
  `missing_enum_variants` has no "product" counterpart. Posing the pattern without the
  rule would give a `match` that looks exhaustive and falls through to
  `axle_panic_msg`.

- **Where**: `crates/2-sema/axle_sema_lowering/src/hir_builder/expr/ctrl/match_expr/pattern_lower.rs`
  (`convert_pattern`: the arm `_ => HirPattern::Unsupported(pat_msg::NON_LITERAL_EXPR)`
  absorbs the tuple and the float), `crates/1-frontend/axle_parser` (no product form in `Pattern`).
- **Docs**: `docs/internal/sema/` (match), `docs/internal/language/` (patterns).
- **What blocks**: the interpretation of `0.0` (`-0.0 == 0.0`, `NaN`) is not settled;
  the coverage rule for a product with labels does not exist.
- **Guard**: a `compile_fail` (clean diagnostic, not `NON_LITERAL_EXPR`) for a tuple
  pattern and for a float.
- **Size**: M (tuple); S (diagnostic alone).
- **Depends on**: a design decision on floating-point semantics.

The string pattern, on the other hand, **is** supported — `HirPattern::StringLiteral`,
with the nullability of the scrutinee stamped by sema so that codegen knows whether it
guards the `null` before `__stringEquals`; it is mentioned here only because the
codegen page filed it with the other two.

### 5.11 Trait / generics surface — residual edges 🟢

The type-system overhaul wired the trait / generics surfaces (landed work in
`git log`). The residual edges below remain (not blockers); they are kept as
**stable, non-sequential ids** so doc / sample cross-references stay valid.

**Still deferred.** Owned-trait representation (single-free of an escaping boxed
primitive, `String` boxing, `own`/`shared` trait-typed fields parse-only —
§5.11.5) and blanket impl membership in the primitive-conformance table
(§5.11.6).

5. **Primitive→trait coercion — escaping single-free residual.** Box-on-coercion
   is wired at every primitive→trait slot. Residual: an escaping heap box
   reached through a *trait-typed binding* is **conservatively leaked**
   (memory-safe), because a trait-typed binding is a borrow-view neither
   `drop_insertion` nor `synth_destructors` claims. True single-free under escape needs
   an **owned-trait representation** (`own D` / boxed-trait); `String` is
   excluded from box-on-coercion — `classify` admits only a trivially-copyable
   scalar (`is_value_primitive`) or a copy-safe `struct` / `enum` value, and
   `HirType::String` is neither — because an escaping boxed `String` would
   use-after-free its buffer.
   - **Where**: `crates/2-sema/axle_sema_passes/src/hir_passes/memory/drop_insertion/` (binding classification, which does not claim a trait reference), `crates/2-sema/axle_sema_passes/src/hir_passes/memory/synth_destructors/`, `crates/0-base/axle_hir_core/src/ty/` (`HirType`).
   - **Docs**: `docs/internal/sema/typing/traits-and-generics.md`, `docs/internal/memory/runtime/destructors.md`.
   - **What blocks**: an owned-trait representation is needed (`own D` / encapsulated trait); `String` stays excluded from box-on-coercion as long as its release is not guaranteed. A design decision before the code.
   - **Guard**: a single-release test for a box escaped through a trait-typed binding.
   - **Size**: L.
   - **Depends on**: §83 (trait-typed field), §5.11.6 (primitive conformance).

6. **Blanket impls have no spelling.**
   An impl block names one concrete target type (a primitive, `string`, a
   `struct` or an `enum`); there is no `_` / `_ where …` form, so a type is
   equipped only by being named. A blanket form would need a declaration-based
   path for primitives to cover an unbounded set. Ergonomics, no soundness.
   - **Where**: `crates/2-sema/axle_sema_lowering/src/hir_builder/type_def/trait_def.rs` (`TraitImplLowering`), `instantiate/bounds.rs` (`satisfies`, under `crates/2-sema/axle_sema_lowering/src/hir_builder/`).
   - **Docs**: `docs/internal/sema/typing/traits-and-generics.md`, `docs/public/recipes/oop.md` ("impl blocks").
   - **What blocks**: the exact membership table cannot represent an unbounded covered set; a declaration-based path for primitives is needed.
   - **Guard**: a `compile_pass` of a bound `<T: Trait>` satisfied without naming the type.
   - **Size**: M.
   - **Depends on**: none.

7. **An impl-block arm cannot read the fields of a struct declared below its trait.**
   Pass 3 lowers declarations in source order and `TraitImplLowering` lowers a
   block's arms where the trait stands, so a struct or enum target declared
   further down is still a reservation whose fields are empty. Repro: a
   `trait Area { fn area(self) : i32; impl Rect : Area { area => self.w } }`
   followed by `struct Rect { w : i32; }` reports **E0016** (`Field w not found
   on type Rect`) at the arm. The same order also hides the block's methods from
   any function declared above the trait. Kind checks and the content checks of
   `hir_checks::impl_target_shape` do not depend on the order.
   - **Where**: `crates/2-sema/axle_sema_lowering/src/hir_builder/pre_passes/lower_decls.rs` (`on_trait`), `crates/2-sema/axle_sema_lowering/src/hir_builder/type_def/trait_impl.rs`.
   - **Docs**: `docs/internal/sema/typing/traits-and-generics/traits.md`.
   - **What blocks**: type definitions and bodies are read in the same pass; the definitions must be laid down separately from the lowering of the bodies so that blocks see all their targets.
   - **Guard**: a `compile_pass` where the target is declared under the trait and an arm reads a field.
   - **Size**: M.
   - **Depends on**: none.

8. **An impl block does not reach a supertrait contract, a nullable receiver, or a struct's `:` clause.**
   - A **supertrait**: `answers_contract` reads the trait's own `methods`, and the box inventory mints only the block's trait, so `trait B : A` + `impl X : B` cannot answer or dispatch an `A` method.
   - A **nullable** struct/enum receiver (`Rect | null`, `?.`): `try_impl_method` peels only the owning wrappers, so the call reports E0015.
   - A **struct type argument with a `:` clause** (no block) in a generic bound: `bound_dispatch` finds no impl row and no class body, so the `TraitMethod` survives with a value receiver and codegen refuses with `TRAIT_DISPATCH_RECEIVER_NOT_PTR`. The shape predates blocks.
   - **Where**: `crates/2-sema/axle_sema_lowering/src/hir_builder/type_def/trait_impl.rs` (`answers_contract`), `crates/2-sema/axle_sema_lowering/src/hir_builder/expr/dispatch/calls/traits/trait_box/mod.rs`, `crates/2-sema/axle_sema_lowering/src/hir_builder/expr/dispatch/calls/traits/trait_fallback.rs`, `crates/2-sema/axle_sema_passes/src/hir_passes/dispatch/bound_dispatch.rs`.
   - **Docs**: `docs/internal/sema/typing/traits-and-generics/traits.md`.
   - **What blocks**: a contract closure for blocks, nullable payload unwrapping, and a static body for a struct's clause method.
   - **Guard**: a `compile_pass` per shape once fixed.
   - **Size**: L.
   - **Depends on**: none.

9. **A trait default whose trait was not known at reservation.**
   A graft row now carries the trait id the reservation could name — a local trait declared above the declarer, or a dependency trait — so a call lowered **above** the class reads the contract (return type, arity, coercions) instead of the placeholder function, which has no body yet. Two shapes still fall back to the reserved function's signature:
   - a local trait declared **below** the declarer (pass 1 has no id for it when the graft is reserved);
   - a stdlib trait whose name lookup misses (the trait is synthesized under a name the reservation does not see).
   A generic trait's contract is deliberately not used: the graft's specialised body is the authority.
   - **Where**: `crates/2-sema/axle_sema_lowering/src/hir_builder/type_def/trait_default.rs` (`defaulted_grafts`), `crates/2-sema/axle_sema_lowering/src/hir_builder/type_def/trait_default_metadata.rs`, `crates/2-sema/axle_sema_lowering/src/hir_builder/type_def/trait_default_value.rs`, `crates/2-sema/axle_sema_lowering/src/hir_builder/expr/dispatch/calls/traits/trait_fallback.rs`.
   - **Docs**: `docs/internal/sema/typing/traits-and-generics/traits.md`.
   - **What blocks**: a trait declared below its declarer has no id at pass 1; a name lookup for a stdlib trait is not the id table's answer.
   - **Guard**: `tests/samples/compile_pass/trait_default_call_above_class.axle` for the fixed shape.
   - **Size**: S.
   - **Depends on**: none.

### 5.12 Overload resolution — no ambiguity detection 🟢

Source (folded): sprint-11 expr-call-dispatch audit (S3).

`resolve_overload` (`hir_builder/expr/dispatch/calls/args/resolution.rs`) now
scores candidates (exact `<` numeric-widened) and picks the tightest, but
when two overloads tie on score the **first by declaration order wins
silently** — no ambiguity diagnostic. A genuinely ambiguous call (two
equally-specific overloads both accepting the args) should be an error,
not an order-dependent pick. Deferred: low priority (no shipped code hits
it; the corpus has no type-based overload set), but a real diagnostic gap.
Fix when overloading gets first-class corpus coverage: emit an "ambiguous
call" error when ≥2 candidates share the minimum score.

- **Where** : `crates/2-sema/axle_sema_lowering/src/hir_builder/expr/dispatch/calls/args/resolution.rs` (`resolve_overload`, lines 58-102).
- **Docs** : `docs/internal/sema/lowering/type-resolution.md` (« Overload scoring »).
- **What blocks** : nothing mechanical; the rule "first by declaration order" has no diagnostic and no corpus exposes a tie. The error code remains to be minted (E-code free, to be verified).
- **Guard** : a `compile_fail` with two overloads of equal score; a unit test of `resolve_overload` on a tie.
- **Size** : S.
- **Depends on** : none.
- > **To reconfirm:** the « Overload scoring » doc describes a « tightest » choice; the behaviour on a tie has not been re-read line by line.

---

### §73. No compile-time assertion 🟢

Zero occurrences of `static_assert` in `crates/`, `docs/internal/` and `docs/`.
A program that wants to check a size or an offset does so at runtime.

**What blocks**: nothing structural, and that is what makes the entry
interesting. The substrate already exists — `SizeOf` and `OffsetOf` are AST nodes
(`crates/0-base/axle_ast/src/expression/mod.rs`) and `axle_sema_core::int_eval`
already evaluates integers under an overflow policy. What remains to choose is the
**const-evaluable scope**: the same question that `§31` poses on `int_eval`, and
the two are answered together or one contradicts the other.

**Where**: `crates/0-base/axle_ast/src/expression/mod.rs` (`SizeOf`, `OffsetOf`),
`crates/2-sema/axle_sema_core/src/int_eval` (integer evaluation).
**Docs**: `docs/internal/sema/` (no dedicated page on compile-time assertions).
**Repro**: no `static_assert` form exists; a program that wants
`sizeof(T) == 8` only learns it at runtime.
**What blocks**: the const-evaluable scope (decision shared with §31).
**Guard**: a `compile_pass` that passes a true assertion and a `compile_fail` on a
false assertion, once the form is chosen.
**Size**: M.
**Severity**: 🟢.
**Depends on**: §31 (scope of `int_eval`).

### §21.8 — `T | null` on a value type **that owns a resource** 🟢

The tagged representation `{ i1 present, T value }` now covers value types, but only
those that own nothing (`HirProgram::is_inert_value_type`). A `struct` carrying a
`string`, an object, a `Shared`/`Weak` handle or an array is refused by
`hir_checks::nullable_repr` with a message that names the reason.

What blocks: releasing should be **conditioned on the
`present` flag**, and
`drop_insertion` has no form for a conditional teardown — it emits the release of an
owning local, not "release if the flag is true". As long as that form does not exist,
accepting the type would trade a clear diagnostic for a silent leak.

The day it exists: the refusal is a single function (`hir_checks/nullable_repr.rs`),
and the representation is already there.

**Where**: `crates/2-sema/axle_sema_passes/src/hir_checks/types/nullable_repr.rs` (refusal),
`crates/0-base/axle_hir/src/program/model/value_types/value_type.rs` (`is_inert_value_type`).
**Docs**: `docs/internal/memory/` (conditional teardown, `drop_insertion`).
**Repro**: `T | null` where `T` is a `struct` carrying a `string` → refusal by
`nullable_repr` with the message that names the reason.
**What blocks**: a conditional teardown form in `drop_insertion` (release if `present` is true).
**Guard**: a `compile_fail` on the refusal of a `T | null` owning a resource must stay
red until the form exists; > **To reconfirm:** the `compile_fail` samples present under
`tests/samples/compile_fail/types/nullable_*` cover the scalars, not this case. A
`compile_pass` once the form is written.
**Size**: L (conditional teardown).
**Severity**: 🟢.
**Depends on**: none.

### §4.1 — Handles in a user class: tag or generation first 🟢

A stdlib class handle is the raw address of a Rust `Box`, widened to `i64`, with no
in-band tag. For the stdlib, this model is sound by construction:

- **No wrong `T`**: codegen emits the FFI symbol typed by the *static* type of the
  receiver, so a `HashMap` handle never reaches a method of another class.
- **No fatal double `close`**: `close()` releases the resource and never the record —
  it is idempotent, and releasing the resource is a duty of the author held by E0511
  (`hir_checks/closeable_check.rs`).
- **A single destructor for the `Box`**: every production call to `handles::release` is
  a `__release` shim, which `drop_insertion` inserts at the scope exit of the sole
  owner. A handle passed to `spawn`, stored or returned is removed from that owner.

**What blocks**: nothing today — no surface exposes a handle to a user class. The day
one does, the first two guarantees no longer hold (the symbol is no longer emitted by
the compiler), and a choice must be made beforehand: a
`struct Handle { tag: u16, generation: u16, ptr }` packed into 64 bits (a mask per
access, and detection of a use-after-free), or a process-wide set of live handles
consulted in `with` / `with_mut`.

**Where**: `crates/2-sema/axle_sema_passes/src/hir_checks/ownership/closeable_check.rs` (E0511,
release duty), `crates/3-codegen/axle_codegen_lowering/src/stmt/cleanup.rs`
(`__release` shim inserted by `drop_insertion`).
**Docs**: `docs/internal/memory/` (destructors, `runtime/destructors.md`); `docs/internal/stdlib/`.
**Repro**: no surface exposes a handle to a user class today.
**What blocks**: nothing; the choice (packed tag/generation, or a process-wide set of
live handles) is to be made before the first user surface.
**Guard**: a use-after-free test on a user handle, to be written with the surface.
**Size**: M (the choice), then M for the chosen implementation.
**Severity**: 🟢.
**Depends on**: none.

### 251. No loop label 🟢

`StatementKind::Break` / `Continue` carry no label
(`crates/0-base/axle_ast/src/statement.rs:104`), and the doc states it without
lamenting it (« nested loops are swallowed by the inner-most »). Leaving a double
loop is therefore written with a sentinel boolean re-read at the head of the outer
loop, or by extracting a function — two forms that the real corpus uses.

**What blocks**: nothing. A field on the two AST nodes, one on the HIR (targeting of
the `BreakStmt` / `ContinueStmt`), one LLVM label per labelled loop. It is the smallest
language workstream identified in this ledger.

**Guard**: a `compile_pass` with two nested loops exiting through `break outer;`, plus
a `compile_fail` on a label that names no enclosing loop.

**Where**: `crates/0-base/axle_ast/src/statement.rs` (`StatementKind::Break` /
`Continue`, field-less variants), `crates/2-sema/axle_sema_passes/src/hir_checks/flow/break_continue.rs`
(resolution by `loop_depth`, E0008 / E0013).
**Docs**: `docs/internal/sema/checks/` (the `break_continue` page);
`docs/internal/language/` for the loop surface.
**Repro**: write `for (i of 0..3) { for (j of 0..3) { break outer; } }` — not accepted
(no label field in the AST). Verified finding: `Break` and `Continue` remain field-less variants.
**What blocks**: nothing structural (AST field, HIR field, LLVM label per labelled
loop). A surface decision only: the syntax of the label.
**Size**: M.
**Severity**: low (workaround with a sentinel boolean).
**Depends on**: §230 (shape of the `for` loop).

### 252. A reserved word is reserved everywhere, and the diagnostic does not say so 🟢

`KEYWORDS` (`crates/1-frontend/axle_lexer/src/keywords.rs`) is a **flat** list, and it
contains `type`, `of`, `drop`, `super`. `of` only makes sense in `for (x of xs)`, and
`drop` only before an operand (`drop x;`) or as the name of the destructor.

The refusal is paid twice — an impossible name (`BitmapFont::of(face)`, any field
named `type`) and a message that **points at the name
without saying it is taken**,
which sends the author looking for a typo where there is a collision.

**To close it**: a diagnostic that names the reserved word; a **contextual** `of`
(only the `for` header parser recognises it); a contextual `drop`, like `share` and
`unshare`.

**Guard**: a `compile_fail` per word, whose message names it, and a `compile_pass`
that declares an `of` method on a user class.

**Where**: `crates/1-frontend/axle_lexer/src/keywords.rs` (`KEYWORDS`, flat list:
`type`, `super`, `drop`, `of`), `crates/1-frontend/axle_parser/src/parser/cursor.rs`
(`expect_identifier`, which already accepts `shared` / `ptr` / `new` / `self` as names),
`crates/1-frontend/axle_parser/src/messages.rs`.
**Docs**: `docs/internal/language/` (reserved-word surface); `tests/programs/smalt/LIMITATIONS.md` §2.3 (case encountered).
**Repro**: `BitmapFont::of(face)` or `let of = 1;` — the parser rejects the name.
**What blocks**: a surface decision (which words stay reserved; `of` and `drop`
contextual). The diagnostic message: `> **To reconfirm:**` the exact text of
`messages::expected_identifier` has not been re-read for this entry.
**Size**: M.
**Severity**: low (workaround by renaming).
**Depends on**: §300 (`Thread` in the prelude), §302 (surface ergonomics).

### 3.5 Lambdas — the captures that are still refused

The three forms that have no environment are delivered. A non-capturing lambda is
lifted into a `HirFunction` and becomes a `FnValue(fid)`; a lambda that captures a
scalar by value — or a co-owned `Shared<T>` — lifts its body and becomes a
`HirClosure` carrying `captures: Vec<Capture>` (source, mode, `refcount_on_capture`),
each capture read being rewritten into `HirExprKind::EnvCapture` and read in the
creating frame. It is `hir_passes::escape` (walker `EscapeCollector`) that chooses the
tier of the environment — stack in an alloca, or heap freed by `DropClosureEnv` — and
`ClosureEnvLayout` gives codegen the field types. What remains refused, with a pointed
diagnostic: capturing `self` or nesting a capturing closure (E0700); capturing a
non-scalar owning value (E0731); writing into a capture (E0733); making a capturing
closure cross `spawn` / `await` (E0734). The `async` syntax for lambdas does not exist:
the parser sets `is_async: false` on every lambda (`axle_parser::expressions::lambda`),
it is PROP-068 (§15.5). The surfaces below await the end of this list:

- `Optional.map` / `Optional.filter` / `Optional.ifPresent`
- `Stream<T>` API (Java 8 shape: filter / map / flatMap / forEach /
  collect / reduce)
- `Map.computeIfAbsent`
- `ArrayList<T>.sort(cmp : (T, T) => i32)` — sort with a **custom comparison
  passed inline as a non-capturing lambda** (TS-style `(a, b) => i32`), instead
  of the default `sort()` order, driving the `compare`-shaped introsort with the
  user comparator. `ArrayList` ships `sort()` / `sortDescending()` /
  `sort(dir : Sort)` and no function-typed overload. The method-overload
  machinery it needs works on a generic stdlib class, and non-capturing lambdas
  compile. Remaining work: thread the comparator through a dedicated comparator
  introsort (the current introsort calls the `compare` builtin directly). A
  comparator that captures `self` or nests a capturing closure still waits on
  the E0700 enabler.

- **Where**: `crates/2-sema/axle_sema_passes/src/hir_passes/memory/escape/` (`EscapeCollector`), `crates/5-stdlib/axle_stdlib/axle/` (surfaces absent: `Optional.map`, `Stream`, `Map.computeIfAbsent` are not found), `crates/5-stdlib/axle_stdlib/axle/collections/` for `ArrayList.sort(cmp)` (the search finds only `sort` / `sortDescending`, with no functional overload).
- **Docs**: `docs/internal/stdlib/collections.md` (« Sort algorithm selection »), `docs/internal/sema/` (escape).
- **What blocks**: (1) the Optional / Stream / computeIfAbsent surfaces await the capture model (§3.5 itself: the captures of `self` and nested closures remain E0700); (2) `ArrayList.sort(cmp)` awaits a functional overload and an introsort that calls the user comparator instead of the built-in `compare`.
- **Guard**: a `compile_pass` of a `sort` with a non-capturing lambda; a `compile_fail` E0700 for a comparator capturing `self`.
- **Size**: M per surface.
- **Depends on**: E0700 (§3.5 itself); §15.1 is not required.
- > **To reconfirm:** `crates/5-stdlib/axle_stdlib/README.md` ("Known limitations") confirms the absence of the lambda surfaces; the exact state of the `sort(cmp)` overload has not been replayed.

### 5.6 Match exhaustiveness beyond `bool`

Source (folded) : sprint-01 sema checks audit, item C9.

The exhaustiveness checker covers `Bool`, plain enums and enums with data: a
match on an enum scrutinee names each uncovered variant
(`match_not_exhaustive_enum`), a `Nullable<Enum>` scrutinee counts `null` as an
extra obligation (`match_expr::missing_enum_variants`), and payload-binding
`HirPattern::EnumVariant` arms count for coverage. Residual: **sealed class
hierarchies** for exhaustive catch arms — `match_expr` declines class
exhaustiveness outright, and there is no `sealed` keyword; it needs RTTI
dispatch plus a sealed-set closure analysis.
- **Where**: `crates/2-sema/axle_sema_lowering/src/hir_builder/expr/ctrl/match_expr/` (`missing_enum_variants`).
- **Docs**: `docs/internal/language/` (enums, match), `docs/internal/sema/`.
- **What blocks**: no `sealed` keyword; the sealed-set analysis does not exist.
- **Guard**: a `compile_fail` on a `match` over a class hierarchy without `default`.
- **Size**: L.
- **Depends on**: RTTI dispatch (`axle_common::abi::rtti`) and the `sealed` syntax (design to be decided).

### 5.7 Loose-numeric `Return` / `CallArgument` (design discussion)

Source (folded) : sprint-01 sema checks audit (sema A1).

`AssignContext::CallArgument` and `AssignContext::Return` accept
`i64 → i32` silently by design — the catch-all
`_ => from.is_numeric() && to.is_numeric()` arm in
`assignability/rules.rs`, which sits below the cross-signedness and
float→int refusals but above no narrowing rule of its own.
Tightening the rules would break a lot of stdlib FFI signatures
that currently pass `i64` where the extern "C" fn expects `i32`.
Open as a **design discussion** rather than a code fix : audit
the stdlib for legitimate-but-loose call sites before refining
the rules. Closing this means either accepting the looseness as
permanent or doing a stdlib-wide migration to typed widths.

- **Where**: `crates/2-sema/axle_sema_core/src/assignability/mod.rs` (`AssignContext`, rules of `rules.rs`), `crates/5-stdlib/axle_stdlib/axle/ffi/libc/` (FFI signatures).
- **Docs**: `docs/internal/sema/typing/` (assignability).
- **What blocks**: a design decision (tolerate or tighten); tightening breaks the FFI signatures that pass `i64` for `i32`.
- **Guard**: a `compile_fail` for `i64 → i32` in `Return` once the decision is taken; the test `int_to_float_accepted_in_loose_contexts` holds the opposite path.
- **Size**: M (stdlib migration) or S (documented acceptance).
- **Depends on**: a design decision only.

### 15.5 Syntax coherence sweep — remainder

Source: [`../audit/proposals/language/syntax-propositions-ouvertes.md`](../audit/proposals/language/syntax-propositions-ouvertes.md)
— the proposals still open, on the syntax side as on the sema side.
PROP-068 (async lambda parsing) stays gated on closures.
The nullable was **settled in the opposite direction** from PROP-002: it remains
`T | null`, see
[`../audit/decisions/axle-syntax-coherence-audit.md`](../audit/decisions/axle-syntax-coherence-audit.md)
§2.

What remains open in the syntax coherence catalogue comes down to three
entries, each reproduced:

- PROP-049: `?[idx]`, the nullable indexed access. `SafeMethodCall` and `SafeFieldAccess`
  exist (`axle_ast::expression`, built in `axle_parser::expressions::postfix`);
  `SafeIndexAccess` does not exist — `Token::SafeNav` only branches on `(` or an identifier.
- PROP-047: a literal sub-pattern in a variant. `Some(x)` binds, `Some(0)` is a parse error.
- PROP-029: `parse_field_separator` still accepts `,`, `;` or nothing indifferently between
  two fields — the corpus was normalised, not the grammar.

Each proposition is independent.

- **PROP-049 (`?.` on an index)** — **Where**: `crates/1-frontend/axle_parser/src/expressions/postfix.rs` (construction of `SafeMethodCall` / `SafeFieldAccess`), `crates/0-base/axle_ast/src/expression/` (no `SafeIndexAccess` found). `Token::SafeNav` exists (`axle_lexer/tests/operators.rs`). **Docs**: `docs/internal/language/` (operators, `?.`). **What blocks**: a form decision (`a?[i]`), then an AST / HIR node. **Guard**: a `compile_pass` `arr?[0]` and a `compile_fail` outside a nullable. **Size**: M. **Depends on**: `T | null` (§21.8 for value nullability).
- **PROP-047 (literal sub-pattern in a variant)** — **Where**: `crates/1-frontend/axle_parser/` (pattern `Some(…)`), `crates/2-sema/axle_sema_lowering/src/hir_builder/expr/ctrl/match_expr/pattern_lower.rs`. **Docs**: `docs/internal/language/` (match). **What blocks**: the variant pattern accepts only a binder; `Some(0)` is a parse error. **Guard**: `compile_pass` `match o { Some(0) => … }`. **Size**: M. **Depends on**: §112 (pattern coverage).
- **PROP-029 (field separator)** — **Where**: `crates/1-frontend/axle_parser/` (`parse_field_separator`). **What blocks**: the grammar accepts `,`, `;` or nothing; the corpus is normalised, not the grammar. **Guard**: `compile_fail` for a rejected separator (to be chosen). **Size**: S. **Depends on**: `axle_fmt` (canonical output).

### §27 — Field privacy stops at the stdlib threshold

`is_visible_here`
([`hir_builder/visibility/mod.rs`](../../crates/2-sema/axle_sema_lowering/src/hir_builder/visibility/mod.rs))
returns `true` for every rung when `ctx.is_stdlib_module`. The
flag is set only when the **compiled source** is a stdlib module, so it grants nothing
to user code — but inside the stdlib, a field protects no one: none of the 54 `.axle`
files marks a field of a restrictive rung (four `net/` files mark a few of them `pub`),
and one module reads another freely.

This is not a safety hole, it is a hygiene debt: the day the stdlib is annotated, the
short-circuit is removed and the rule holds everywhere. The procedure to check that the
annotation is complete is to remove the stamp and observe that the stdlib still
compiles — a sample that passes **with** the short-circuit proves nothing.

**Where**: `crates/2-sema/axle_sema_lowering/src/hir_builder/visibility/mod.rs`
(`is_visible_here`, short-circuit `ctx.opts.is_stdlib_module` line 81).
**Docs**: `docs/internal/sema/` (visibility page, `visibility`).
**Repro**: remove the `is_stdlib_module` stamp, then compile the stdlib: that is the
only completeness check (no measurement made here).
**What blocks**: the annotation of the stdlib rungs (`axle_stdlib/axle/`), which is not
done; the short-circuit remains necessary as long as it is missing.
**Guard**: a `compile_fail` that reads a private field of a stdlib module once the
short-circuit is removed.
**Size**: M (annotation of the stdlib, then removal of the short-circuit).
**Severity**: 🟢 (hygiene debt: user code does not benefit from it).
**Depends on**: `§11.2` (stdlib modules to finish).

### §28 — A struct literal initialises a field the site does not see

`S { champ: … }` does not go through `lookup_field`: the literal builds the whole
value and sets each field by its name, without consulting the rung. The **write**
through an existing value is refused, the **construction** is not.

Refusing the construction would put the migration on the most common gesture of the
corpus, for a small gain: the literal sets a new value, it does not cross an
encapsulation already established. To be decided deliberately, not by omission — hence
this entry.

**Where**: `crates/2-sema/axle_sema_lowering/src/hir_builder/expr/access_grp/access.rs`
(`lookup_field`, called for field reads and writes, not for the construction literal).
**Docs**: `docs/internal/sema/` (member visibility).
**Repro**: `S { champ: 1 }` from a module that does not see `champ` compiles;
`s.champ = 2` on an existing value is refused.
**What blocks**: a language decision (accept the construction as a "new value" or
refuse it), not missing code.
**Guard**: a `compile_fail` on `S { champ: … }` once the decision is taken.
**Size**: S.
**Severity**: 🟢.
**Depends on**: none.

### 230. The `for … of` loop does not express what `while` still covers

All the `for` forms observed in the corpus reduce to `for (v of 0..n)` /
`for (v of 0..x.y)`. Missing: a step (`for (i of 0..n step 2)`), descent
(`for (i of n..0)` or `.rev()`) and the index of an array (`for ([i, v] of arr)`).
As long as these cases are not covered, the code works around them with manual
increment (`x = x + 1`, including the `i = i + 1` at the end of a `while`) and with
the `while` with two counters.

Nothing is technically blocking: it is a **surface decision** (the grammar of `for`)
before it is a workstream. The classic `for` (`for (…;;)`) already covers an arbitrary
step; what is missing is the `of` form. To be settled together with the `for` vs
`while` syntax question (`of` keyword, parentheses) that §15.5 leaves open.

**Where**: `crates/0-base/axle_ast/src/pattern.rs` (`ForPattern`, `Destructure`
variant), `crates/1-frontend/axle_parser/src/statements/loops.rs` (`finish_for_of`),
`crates/2-sema/axle_sema_lowering/src/hir_builder/stmt/loops.rs` (`for_of`),
`crates/2-sema/axle_sema_lowering/src/hir_builder/stmt/loops/for_of_array.rs` (`desugar`),
`crates/2-sema/axle_sema_passes/src/hir_checks/types/range_check.rs`.
**Docs**: `docs/internal/sema/checks/range-and-double-await.md` (E0517/E0518);
`docs/internal/errors/codes/ownership-and-bounds.md` (section *Iteration*).
**Repro**: `tests/samples/compile_fail/loops/for_of_collection.axle` (E0517 on a
collection) and `tests/samples/compile_fail/loops/for_of_int_iterable.axle`.
**What blocks**: the grammar of `for` (surface decision, §15.5). The desugaring of an
array already exists; the rest is a new form.
**Guard**: `tests/samples/compile_pass/loops/for_of_static_array.axle` holds the
iteration of an array; one `compile_pass` sample per new form.
**Size**: M.
**Severity**: low (ergonomics; the workaround is correct).
**Depends on**: §15.5 (`for`/`while` syntax), §251 (loop labels).
> **To reconfirm:** the destructuring `[i, v] of arr` is accepted by the parser
> (`ForPattern::Destructure`) but I have not verified whether sema binds it for an array.

### 292. No constant associated with a type

The language has **no constant associated with a type**. The bounds of a primitive are
written neither where they belong (`i32::MIN`), nor as a method of a value, so
`axle/numeric/math.axle` delivers `i32Min()` / `i32Max()` / `f64PositiveInfinity()` /
`f64NotANumber()`, and the unsigned maxima have **no** name at all — they are written
`4294967295` or `~(0 as u32)` (same root cause as the "named constants" half of §20).

`::` **already** reaches a static member (`Color::Red`, `Account::MAX_OVERDRAFT`,
`Async::sleep`). What is missing is the resolution of a name on a **primitive type** — a
name-resolution workstream, not a grammar one.

**Repro**: `let m : i32 = i32::MIN;` fails; `math::i32Min()` exists
(`crates/5-stdlib/axle_stdlib/axle/numeric/math.axle`, `fn i32Min() : i32`).

**What it closes**: about a dozen free stdlib functions, and the writing of the unsigned
bounds of §20.

**Guard**: a `compile_pass` on `i32::MIN` / `u32::MAX` / `f64::NAN`, and the
corresponding free functions removed in the same batch.

**Where**: `crates/5-stdlib/axle_stdlib/axle/numeric/math.axle` (`i32Min`, `i32Max`,
`f64PositiveInfinity`, `f64NotANumber`), `crates/2-sema/axle_sema_lowering/src/hir_builder/`
(resolution of `Type::NAME` paths, to be extended to primitives).
**Docs**: `docs/internal/stdlib/numeric.md` (the surface of the bounds);
`docs/internal/language/declarations.md` (static members via `::`).
**What blocks**: a name-resolution workstream on a primitive type — not grammar. The
named constant has the same cause as §20 (named constants).
**Size**: M.
**Severity**: low (ergonomics; the functions exist).
**Depends on**: §20 (unsigned integers).

---

### 293. `mut` on a parameter carries two meanings

`mut` governs two distinct channels: the mutability of the **binding** (`var n = 0;`)
and the reassignability of a **parameter** (`fn f(mut x : Point)` / `fn m(mut self)`).
The tricky case is documented as such: `lower_param` stamps `Mutable` on **all**
parameters, so `fn f(x : i32) { x = 7; }` compiles whereas `let x = 0; x = 7;` is
**E0004** — two identical-looking `x`, two opposite semantics, one line apart.

Two outcomes, to be settled: rename the ownership prefix (so the word `mut` becomes the
only mutability of the binding), or make a parameter non-reassignable like a `let`
(which has a cost: `args[i] = …` on a parameter becomes illegal).

**Repro**: `fn f(x : i32) { x = 7; }` compiles; `let x = 0; x = 7;` is E0004.

**Guard**: the decision fixed by a `compile_pass` and a `compile_fail` that encode it.

**Where**: `crates/2-sema/axle_sema_lowering/src/hir_builder/function/lower_param.rs` (line 57,
`mutability: Mutability::Mutable` on each parameter), `crates/0-base/axle_common/src/lang.rs`
(`Mutability`), `crates/1-frontend/axle_parser/src/statements/variables.rs`
(`binding_mutability`).
**Docs**: `docs/internal/language/declarations.md` (three channels: ownership, sharing,
mutability).
**Repro**: `fn f(x : i32) { x = 7; }` — finding verified on reading: the parameter is
stamped `Mutable`; `let x = 0; x = 7;` is E0004.
**What blocks**: a language decision (rename the ownership `mut` prefix, or make the
parameter non-reassignable, which forbids `args[i] = …`).
**Size**: M.
**Severity**: medium (two semantics for one word, one line apart).
**Depends on**: §302 (surface ergonomics).

---

### 297. `drop()` names the destructor with Rust's word for "free"

`drop()` is a **user destructor**: the compiler already synthesises the per-field cleanup, and the body of `drop()` runs **before** it. A developer coming from Rust reads `drop()` as "I free" — which is false, and dangerous if they free by hand what the compiler will also free.

`constructor` / `destructor` would answer and align the vocabulary. It is a surface **break** (the whole corpus, `tests/samples` included), so it is to be done in a batch with the other renamings, preceded by a choice: `destructor`, `destroy()` or `finalize()`.

**Repro**: `drop` is in the flat list of
`crates/1-frontend/axle_lexer/src/keywords.rs`; a class declares `drop()` for its destructor.

**Guard**: a `compile_pass` on the new spelling and a `compile_fail` on the old one, once the break is made.

**Where**: `crates/1-frontend/axle_lexer/src/keywords.rs` (`drop` in `KEYWORDS`),
`crates/1-frontend/axle_parser/src/declarations/structs/class.rs` (`parse_destructor`,
which reads `drop() { … }`), `crates/1-frontend/axle_parser/src/messages.rs`
(`OrphanAnnotationSite::Destructor`).
**Docs**: `docs/internal/memory/runtime/destructors.md` (the user destructor and
the per-field synthesis).
**Repro**: `class C { drop() { … } }` — the body runs before the per-field cleanup
(verified finding: `parse_destructor` reads `drop`).
**What blocks**: a naming choice (`destructor`, `destroy()`, `finalize()`), then
a surface break that touches the whole corpus and `tests/samples`.
**Size**: M.
**Severity**: low (misleading reading; a double-free is possible if the author frees by hand what the compiler also frees).
**Depends on**: §302.

---

### 302. Surface ergonomics: the proposals of the second review

A second, independent review raised proposals that cost almost nothing compared with
their effect, and the first review takes them all over. None is a workstream: these are
grammar and resolution decisions, each with its repro.

| # | Proposal | Effect | Repro |
|---|---|---|---|
| 1 | **Implicit member `.Variant`** when the expected type is known (`match e.kind { .Quit => … }`) | removes the `Enum::` noise from a whole file | `match e.kind { .Quit => … }` is a parse error |
| 2 | **Inference from the target** (`let l : ArrayList<i32> = new ArrayList();`) | the most repeated line in the docs | `new ArrayList()` without a type argument is E0001 |
| 3 | **Collection literals** (`[a, b, c]` → `ArrayList<T>` / `HashMap<K,V>`) | the `new` + three `add` pattern disappears | `let l : ArrayList<i32> = [1, 2, 3];` fails |
| 4 | **`using`** (TS 5.2): `using f = open(p);` | removes `let` / `defer` pairs; E0511 accepts it as proof | `using` does not parse |
| 5 | **`! A \| B`** instead of `! A, B` | aligns the separator on `T \| null` and `catch e : A \| B` | `fn f() : i32 ! A \| B` does not parse |
| 6 | **Deduplication of `extern "C"` declarations** | removes the suffixed symbols (`malloc.1`) | two `extern "C"` of the same name in a crate |

Two proposals from this same list are **already in the ledger** and are not duplicated here:
default parameters (§253) and automatic module discovery (§254).

**Guard**: a `compile_pass` per retained proposal, a `compile_fail` for the refused form.

**Where**: `crates/1-frontend/axle_lexer/src/keywords.rs` (`using` absent from the list;
`defer` and `catch` present), `crates/1-frontend/axle_parser/src/` (`match` patterns,
`!` types, `new`), `crates/2-sema/axle_sema_core/src/error/msg/` (E0001, E0511).
**Docs**: `docs/internal/language/` (surface: `match`, exceptions, types);
`docs/internal/errors/codes/` (E0001, E0511).
**What blocks**: each proposal is a grammar or resolution decision; none has a shared
mechanical prerequisite. The first step that needs no decision: write the `compile_fail`
that fixes the form refused today.
> **To reconfirm:** the repros in the table were replayed on the binary, except line 4 (`using`), which relies on the absence of the word from `KEYWORDS`, not on the
> parser's message.
**Size**: S to M depending on the proposal (1, 5 and 6 are S; 2 and 3 are M; 4 is M).
**Severity**: low (ergonomics).
**Depends on**: §253 (parameter defaults), §254 (module discovery), §300 (`Thread` in the prelude), §297 (`drop()`).

---

### §497. No runtime `assert`, and the only hard-abort primitive is an `extern "C"` of the `ffi/` module 🟡

Hard-aborting a program (an invariant one does not want caught) is written only with
`std::ffi::panic::panicMsg`, a raw foreign declaration typed `void`. The catchable
assertions exist (`requireTrue`, `checkState`, `fail` of `std/core/checks` raise an
`IllegalArgumentException` or `IllegalStateException`); an assertion that **cannot be caught** has no name. The eight helpers of `checks` do not say either *when* to call them.

**Where**: `crates/5-stdlib/axle_stdlib/axle/core/checks.axle`, `crates/4-runtime/axle_runtime/src/exception/panic.rs`.
**Docs**: `docs/internal/stdlib/core.md` (`std/core/checks`); `docs/internal/stdlib/surface-convention.md`.

**What blocks**: nothing mechanical. A surface decision: `std::sys::panic` (or `fail`)
and `assert(cond, msg)` on top of it, and the renaming of `checks` around what the caller
promises. `static_assert` (§73) is the other half; a `Never` type (not planned: a call in
statement position to `panicMsg` or `exit` already closes its path) is what would allow
the abort to hold a value position.

**Size**: S. **Severity**: ergonomics.

**Guard**: a `compile_pass` that calls `assert(true, …)`; a sample that fails it and exits
with the abort code, without going through a `catch`.

---

### §499. No breaking-change policy, and nothing measures what breaks 🟡

The project has chained breaking changes with no migration channel other than the sentence
in the `CHANGELOG`: `Task<T>` to `Future<T>` and `.join()` to `await` (0.16), the reassigned
immutable `let` (0.17), then three breaking changes in one day on 3 November 2026 (positions
and sizes of `ArrayList` as `i64`, strict parsers, date saturation), and `drop p;` replacing
`free(p)`. The showcase library no longer compiles on `main`. The integration corpus
is internal: **nobody knows how many external programs these breaks break**.

**Where**: `CHANGELOG.md` (the `Breaking` heading), `crates/6-tools/axle_cli/src/` (no migration command).
**Docs**: `.claude/audit/decisions/README.md` (the register where the decision is recorded).

**What blocks**: a decision to write before the next breaking wave: surface freeze, a dated
warning before the break, or `axle migrate --from <version>` for the mechanical breaks
(`Task<T>` to `Future<T>` and `.join()` to `await` are such). And a measurement to make
first: compile `examples/` and the known external libraries against the previous and
the next version.

**Size**: M (the measurement), L (`axle migrate`). **Severity**: user trust.

**Guard**: every `Breaking` entry of the `CHANGELOG` carries its migration sentence; the
measurement is replayed before closing a wave.

---

### §472. The findings of review RFC-AXLE-2026-11 (the language surface)

A third independent review — a static audit of doc.axle-lang.dev, v0.18.3, without running
the compiler (source record:
[`../audit/reviews/LANGUAGE_REVIEW_2026-11-03.pdf`](../audit/reviews/LANGUAGE_REVIEW_2026-11-03.pdf)) —
raised 26 findings of syntactic coherence and ergonomics, read through a single question: for
one same need, does the language offer a single idiom? Its thesis: no choice is fatal on its
own; their sum means that "coming from Java, TypeScript or Rust" exempts no one from unlearning.
The foundation (exhaustive match, opt-in nullability, error sets `: R ! E`, defer,
try-with-resources) is not called into question.

As with the second review (§302), what a review says does not count; the file it cites does.
Four findings have been re-verified against today's source (the codes E0761 and E0517, the
`value;` protocol of the catch, the resolution of modules by final segment) and all hold in
0.19. The others carry the reconfirm marker below.

| PDF | Finding | Severity | Repro (form refused or surprising today) | Ledger |
|---|---|---|---|---|
| I-01 | `==` still refuses a tuple and a `T[N]` (E0761), and `i32 == u32` (E0001); `i64 == f64` rounds the integer | 🔴 | `9007199254740993 == 9007199254740992.0` → true; see §582 | new |
| I-02 | `==` silently converts its operands ("converts operands, widening, nullable payloads") | 🟠 | `let n : i64 = 1; let m : i32 = 2;` then `n == m` goes through silent widening | §5.7 |
| I-04 | The colon carries at least seven roles, and two spacing conventions coexist (params `a : i32`, labels `(w: i32)`) | 🟠 | `fn clientSize() : (w: i32, h: i32)` — both spellings in one signature | new |
| I-06 | The list after the name declares three things depending on the keyword: base first (class), backing first (enum), base (exception) | 🟡 | `enum Level : i8, Area { … }` — the first element changes nature | new |
| I-07 | Two instantiation protocols: `new Texture(128)` mandatory, `throw new NotFound(path)` refused | 🟡 | `throw new NotFound(path);` → E0001 | new |
| I-08 | Divergent default visibility: an unmarked struct member is visible across the whole file, a class member is private | 🟡 | `struct Vec2 { x : i32; y : i32; }` — x, y visible across the whole file | §294 |
| I-10 | `if` is a statement, not an expression; choosing a value goes through `?:` or a two-arm match | 🟠 | `let x = if (c) { a } else { b };` cannot be written | §71 (neighbour) |
| I-11 | `for…of` refused on string, iterator typed by trait — two refusals where ranges are "first-class values" | 🟠 | `for (c of s) { }` → E0517 | §230 (neighbour) |
| I-12 | Unlabelled `break` / `continue`: leaving two loops goes through a boolean flag | 🟡 | `outer: for … { break outer; }` does not parse | §251 |
| I-13 | Backticks and quotes lex the same token and both interpolate `${…}`; the backtick adds only multi-line | 🟢 | `` println(`hi ${name}`) `` identical to the quoted form | new |
| I-14 | Enum payload: refuses struct, tuple, fixed array, vector and the enum carrying a payload — no recursive ADT, hence no AST | 🔴 | `enum Expr { Num(f64), Add(Expr, Expr) }` → E0001 | §78, §84 |
| I-15 | `@derive` refused on a class, a struct or a generic enum, on an exception, and `Ord` / `ToString` / `Clone` on a struct or an enum; `Eq` / `Hashable` on a struct or an enum do not record conformance to the trait (`K : Hashable` for a struct is not satisfied) | 🟠 | `@derive(Ord) struct P { x : i32; }` → parser error | new |
| I-16 | Argument labels frozen (E0745), no default values, ambiguous constructor overloads (E0774) | 🟠 | `checker(cells: 1, size: 2)` → E0745, although everything is labelled | §253 (defaults) |
| I-17 | The same out-of-bounds case takes four channels: `a[i]` aborts (not catchable), `get` → `T \| null`, `set` → `bool`, `removeAt` → checked exception | 🟠 | `xs.removeAt(10)` raises where `xs.get(10)` yields null | new |
| I-18 | The handler of an `expr catch` must end with a value-statement (`value;`), signalled by a generic E0001 | 🟡 | `parse(text) catch _ { println("err"); }` → E0001 | new |
| I-21 | `mut` marks three contracts (reassignable binding, parameter written by the callee, receiver); what `mut p` mutates on a struct copied by value is not written | 🟡 | `fn translate(mut rect : Rectangle, …) { rect.w = …; }` | §293 |
| I-23 | Restricted lambdas: scalar and `Shared` captures only; self (E0700), owning capture (E0731), write into a capture (E0733), spawn/await (E0734), no async lambda | 🟠 | `let g = () => self.value;` → E0700 | §3.5 |
| I-24 | Short module spellings resolve by global uniqueness of the final segment: a stdlib version can break an import without any local line having changed | 🟡 | `use std::math;` resolves `std::numeric::math` today, E0014 on the day of a collision | new |
| I-25 | E0001 is a catch-all code: at least eight diagnostics (non-exhaustive, mixed bounds, refused payload, non-boolean guard, handler without a value, unproven downcast, …) | 🟡 | Searching E0001 in the docs leads nowhere unique; no stable help text for editors | new |
| I-26 | Three annotation argument grammars: positional (`@derive`), name-colon (`@vectorize(width: 4)`), name-equals (`@link(symbol = "write")`) | 🟢 | `@link(symbol = "write")` versus `@vectorize(width: 4)` | new |

The review counted twenty-six; I-05 (explicit `self`) is settled (it stays, see
`.claude/audit/decisions/`); I-20 (`malloc` as the spelling of the table) and I-22 (two
vocabularies for `Shared`) are delivered (`new T[n]`, `share` / `unshare`) and removed, as is
I-03 (float division follows IEEE-754), I-09 (a constant is computed from other constants)
and I-19 (a call that does not return closes its path). Eleven of the twenty findings are new
to the ledger; the other nine already have their entry — only two of them neighbours (§71,
§230) — and the reference above is enough: do not duplicate them. The review itself sorts the
remediations into three phases: immediate documentation corrections (the spacing of
annotations, a single "Equality" page, E0001 broken into named codes), additive changes for
the 0.x series starting with I-14 — it is the finding that conditions real uses of `match` —
then equality (I-01/I-02) and the unification of error channels (I-17), breaking changes
reserved for v1.0, the only window where they are free.

**What blocks**: each finding is a grammar, resolution or stdlib decision — none has a shared
mechanical prerequisite, and the breaking ones wait for the v1.0 arbitration. The first step
that needs no decision: write the `compile_fail` that fixes the form refused today, as for §302.
The two critical findings each have an entry already carrying the representation analysis
(§78) and the modernization plan (§84): that is where the work belongs, not here.

**Guard**: one `compile_pass` per retained form, one `compile_fail` per refused form; for I-17,
a stdlib test that refuses the same error condition traversing two channels.

**Where**: `crates/1-frontend/axle_parser/src/` (I-10, I-11, I-12, I-13, I-16,
I-18), `crates/2-sema/axle_sema_core/src/error/` (I-01, I-02, I-25),
`crates/2-sema/axle_sema_lowering/src/hir_builder/pre_passes/use_tree.rs` (I-24),
`crates/5-stdlib/axle_stdlib/axle/collections/` (I-17),
`docs/public/language/tour.md` and the nine pages it expands on (half of the phase 0
remediations are documentation).
**Docs**: `docs/internal/language/` (the surface: `match`, enums, exceptions),
`docs/internal/errors/codes/` (E0001, E0517, E0761, E0772).
> **To reconfirm:** the audit is static and covers v0.18.3; the review of 2026-10-14 had 11
> false findings out of 31 against the day's source. Four are re-verified here (see the
> introduction); the eleven "new" ones are not verified one by one — each is verified when
> one works on it, through its `compile_fail`.
**Size**: S to L depending on the finding (I-14 is already rated M to L under §78; I-23 is
L; half of the breaking ones are S).
**Severity**: two critical (I-01, I-14), eight high, the rest medium or low.
**Depends on**: §78, §84 (I-14), §3.5 (I-23), §251 (I-12), §253 (I-16),
§293 (I-21), §294 (I-08), §5.7 (I-02), §71 (I-10), §230 (I-11),
§302 (the second review, same guard rules).

---

### 483. A `match` pattern refuses a value `struct` while the class works

`match p { P { x: v, y: _ } => v }` on a value `struct` returns **E0776**
("a value-type struct has no pointer for the pattern to read through");
the same pattern on a `class` compiles. `let (a, b) = pair` destructures a
tuple, but `match pair { (x, y) => … }` is a parse error (the tuple pattern is §112).

**Where**: `crates/2-sema/axle_sema_lowering/src/hir_builder/expr/ctrl/match_expr/pattern_lower.rs`
(the struct pattern reads the fields through a pointer),
`crates/1-frontend/axle_parser` (no form is produced into `Pattern`).

**Docs**: `docs/internal/language/enums-and-matching.md`, `docs/internal/sema/` (match).

**Repro**:
```axle
struct P { x : i32; y : i32; }
class  Q { pub x : i32; pub y : i32; constructor() { self.x = 1; self.y = 2; } }
fn main() : i32 {
    let p = P { x: 1, y: 2 };
    let a = match p { P { x: v, y: _ } => v };   // ✗ E0776
    let q = new Q();
    let b = match q { Q { x: v, y: _ } => v };   // ✓
    return a + b;
}
```

**What blocks**: the lowering of a struct pattern must read the inline slots (or copy
the value) instead of dereferencing a pointer. The tuple pattern (§112) remains
independent: its coverage rule is the blocker.

**Guard**: a `compile_pass` that destructures a value `struct` in a `match`, and a
`compile_fail` for the tuple pattern until §112 is delivered.

**Size**: M. **Severity**: medium (natural pattern refused).

**Depends on**: §112 (tuple pattern), §83 (ownership of a trait-typed field).

### 484. Memory surface: what remains after `share` / `unshare` / `new T[n]`

`share`, `unshare`, `downgrade`, `upgrade` and `new T[n]` are delivered, `malloc`
has left the user vocabulary (`E0001`) and `new shared` as well as the static forms
`Shared::*` / `Weak::upgrade` no longer exist. Remaining:

- **The `own x` marker at the call site**: decided as removed (an owned value already
  is one; `own` remains a parameter contract). It is still accepted by the parser.
- **`own` on a `Shared<T>` parameter**: should be an error; the transition is named
  `unshare`.
- **`new T[n](v)`**: the form with filling, which requires a drop of the overwritten
  elements when `T` owns something.
- **`drop a;` on a `new T[n]` of owning elements**: frees the buffer without going
  through the destructors of the elements (the elements are freed by their own `drop`).

**Guard**: a `compile_fail` per refusal above.

**Size**: M. **Severity**: surface (language decision).

**Depends on**: none.

---

### 486. A cycle of strong `Shared<T>` references is not detected

**Not implemented.** A cycle made only of `Shared<T>` edges leaks its storage and
nothing reports it: cutting one of the edges with a `Weak<T>` is the author's work.
The writing rule is that a reference which points back toward the owner (child to
parent, observer to subject, cache to source) is weak.

A detection would be a sema analysis on the graph of the `Shared<T>` fields of
classes: a strongly connected component of strong fields is a possible cycle, to be
reported unless an edge is `Weak<T>` or nullable and broken.

**Repro**: two classes, each with a `Shared<Autre>` field, linked to one another;
`ALLOC_BALANCED` fails, without a diagnostic.

**Guard**: a `compile_fail` on the direct cycle of two classes, plus a `compile_pass`
of the same graph with a `Weak<T>` edge.

**Size**: M. **Severity**: silent memory leak.

---

### 488. A task that parks while holding a lock is seen by no one

A task that parks while holding a lock that a task of the same carrier needs leaves that
carrier running without making progress, and nothing detects it.

**Repro**: two tasks on one carrier; the first takes a `Mutex` then waits on an `await`,
the second requests the same `Mutex`.

**Guard**: a sample that must either terminate or be refused at compile time.

**Size**: M. **Severity**: silent block.

---

### 485. Range types, numeric analysis and multidimensional iteration

Design proposal added to the repository on 2026-11-06. Full plan:
[`../audit/proposals/types-and-contracts/range-types-and-multidimensional-iteration.md`](../audit/proposals/types-and-contracts/range-types-and-multidimensional-iteration.md).

**Status: proposal, nothing is built.** The plan covers seven phases:

1. **Range types** — bounds in the primitives (`i32<0..100>`), validation, runtime check
   when the value is not proven, simple propagation.
2. **Numeric analysis** — intervals on operations, refinement in branches, mutations,
   overflows, congruences/multiples, parity, first relations.
3. **Interprocedural** — function summaries, propagation to call sites, inter-module
   metadata, contracts.
4. **Loop analysis** — intervals and congruences of indices, iteration count, invariants,
   bounds-check elision.
5. **Multidimensional for** — Cartesian product of ranges, independent steps, traversal
   order defined by the language, dedicated HIR representation.
6. **Multidimensional types** — `Vector<T,N>`, `Matrix<T,R,C>`, `MatrixView<T>`, `Tensor`,
   consistent static and dynamic dimensions.
7. **Advanced optimizations** — interchange, tiling, fusion, SIMD, unrolling, locality,
   parallelization under dependency conditions.

**Not to rebuild** — the plan overlaps mechanisms already present:

- `hir_analyses::bounds` (value-range), `hir_analyses::relational` and the domains of the
  kernel (`intervalles`, `différences`, `congruences`): phase 2 is an **extension** of
  these domains, not a second engine.
- `loop_bounds_hoist` and the bounds analysis at lowering: the interval of the variable
  `for (i of 0..n)` is already inferred.
- `new T[n]` (commit `02de94eb2`): the dynamic buffer of phase 6 exists.
- `refinement-contracts.md`: `@requires` / `@ensures` cover §4.4 of the plan.

**Three surface decisions to take before phase 1**:

1. **Bounds vs generics.** `i32<0..100>` parses as `i32` applied to generic arguments.
   Choose an unambiguous spelling (`i32 range 0..100`, `i32[0..100]`, or a `where`) and
   freeze it with `compile_pass` / `compile_fail`.
2. **Multidimensional `for`.** `for (x, y) of (0..w, 0..h)`: decide whether the tuple of
   ranges is a native iterable or a dedicated form, and write the traversal order (last
   axis contiguous) into the spec.
3. **Const generics.** `Matrix<T, R, C>` and `Tensor<T, …>` require dimension parameters at
   the type level; Axle has only type generics. A prerequisite of phase 6, not a detail.

**Other surface points**: `usize` does not exist (`u64`/`i64`); `for i in` is not the Axle
syntax (`for (i of …)`); the `step` does not exist; the inclusive bounds of the plan must
be aligned with the `..`/`..=` convention already adopted by Axle ranges.

**What blocks**: the syntax decision for bounds (1), then phase 1 is local (type system +
constant verification + runtime check). Phase 6 is blocked by const generics. Phase 5 by
the HIR representation of a multidimensional `for` (today `for…of` is lowered to a simple loop).

**Guard**: a `compile_pass` / `compile_fail` per form (valid bound, impossible bound, proven
value without check, unknown value with check), then one sample per phase; the propagation
invariants (interval of `a + b`, branch refinement, congruence of `a / 2`) are analysis
tests, not execution samples.

**Size**: L. **Severity**: surface (language decision).

**Depends on**: §112 (tuple patterns, for multidimensional destructuring), §230 (`for…of`),
§484 (memory surface and storage of matrices),
`../audit/proposals/types-and-contracts/refinement-contracts.md` (contracts).

### §847 — A string keeps an unknown escape as written, and `${` cannot be written literally 🟢

```axle
println("a\qb");      // prints a\qb: a typo (\q for \t) becomes text
let x = 2;
println("\${x}");     // prints \2: `\$` is not an escape, the hole opens anyway
```

A `char` refuses any escape it does not know (lexer error); a string keeps it as written.
This is a written choice (`docs/internal/language/types.md`, "An escape names a character
or is refused") and frozen by `test_unescape_string_unknown_escape_is_kept_as_written`
(`crates/1-frontend/axle_lexer/src/literals.rs`). It has two consequences:

- an error in an escape passes without a diagnostic;
- no form writes a literal `${` in a string. The workaround is `"$" + "{x}"`.

**What blocks**: a language decision, between two paths that can be combined:

| Path | Effect | Cost |
|---|---|---|
| refuse an unknown escape in a string, as in a `char` | the mistake becomes an error; `"\${x}"` is refused, which leads back to the workaround | no syntax; count beforehand the `\` in the corpus followed by a character outside the list |
| add `\$` to the escapes | `"\${x}"` writes `${x}` | a new form, to be approved |

**Where**: `crates/1-frontend/axle_lexer/src/literals.rs` (`unescape_string`),
`docs/internal/language/types.md`, `docs/public/language/tour.md` (strings).

**Guard**: the lexer test above inverted according to the path chosen; a `compile_fail` on
`"a\qb"` if the unknown escape is refused.

**Size**: S. **Severity**: 🟢 (surface; no compilation fault).

### §852 — Assigning a non-null value does not make the variable non-null 🟢

```axle
var n : i32 | null = null;
n = 7;
let s = n.toString();   // E0001 « the binding is not proven non-null in this scope »
n ??= 7;
let t = n.toString();   // same refusal
```

The non-null proof (`null_scope`) is learned only from a test: `if (x != null)`, or the
`else` of an `if (x == null) return`. An assignment only **erases** it, when the value may
be null (`invalidate_null_narrowing`,
`crates/2-sema/axle_sema_lowering/src/hir_builder/expr/assignment/narrowing.rs`). `??=` goes through
the same gate (`logical_compound`, `assignment/compound.rs`): its value, `n ?? 7`, is non-null
by construction, but nothing marks the variable. The operator whose only role is to make a
variable usable leaves it as unusable as before.

**What blocks**: the scope rule of the proof.

- An assignment in a branch proves nothing after the join, if the other path did not make it.
- The proof must be dropped on the return of a loop, and on any possibly-null write (this
  second point is already held).
- A call that takes the variable as `mut` can set it back to `null`.

The proof is written within the frame of the assignment, with the discipline a test already applies.

**Where**: `crates/2-sema/axle_sema_lowering/src/hir_builder/expr/assignment/{narrowing,compound}.rs`,
`crates/2-sema/axle_sema_lowering/src/hir_builder/expr/leaves/identifier.rs` (`nullable_smart_cast`).

**Docs**: `docs/internal/sema/typing/type-narrowing.md`.

**Guard**:

- a `compile_pass` for `n = 7; n.toString()` and for `n ??= 7; n.toString()`;
- a `compile_fail` where only one branch assigns a non-null value before a read after the
  join;
- a `compile_fail` where a `mut` call separates the assignment from the read.

**Size**: S to M. **Severity**: 🟢 (refusal of a safe program, worked around with a test).

---

## Exceptions and errors

The failure model: `!` capture, cause of an exception, transport of the failure in the value flow, error families, strict unwinding.

### 263. The failure must travel in the value flow, rather than in a per-thread state 🟠

Value transport is in place (tag in the return, `{ ptr, class id }` in a record belonging
to the caller, no runtime call on this path any more, and a `try` that rethrows nothing
has no rethrow tail any more). What remains, and what keeps `axle_has_exception` alive —
99 to 148 calls in voxel-axle from O1 to O3, measured:

- **The callees that cannot carry the tag**: the stdlib (the bitcode blob is compiled from
  *its* program, hence without the `address_taken` of a binary; `has_internal_linkage`
  keeps it out of the transport), its `#[axle_native]` natives (`process_argAt`,
  `stringToI64`… whose C signature does not carry a tag), the constructors, the
  destructors, `await` / `join` / `spawn`, the dispatch lines and the function values.
  Each keeps the probe of the slot; the passage from one transport to the other happens in
  two places (`emit_failure_exit`, `FailureSource`).
- **The tag is one bit.** The `switch` on a dense tag is not made: a `throw e` of a caught
  variable does not know its class statically, so the handler is chosen by the class
  identifier carried by the record. LLVM turns the chain of `icmp` into a `switch` by itself.
- **The C boundary does not unwind yet**: an Axle exception may cross a C frame and leave
  the cleanups of the frames crossed. Not started.
- **The dynamic carriers**: the record of a coroutine frame is an `alloca` of the resume
  function; it does not survive a suspension. The day a payload has to be held across an
  `await`, it needs a field of the frame. Not started.
- **`await` or `spawn` inside a `try` forces `Possible`**: their escape is "unnamed", which
  no clause covers. Naming the declared set of the awaited callee would make the rethrow
  tail removable exactly where asynchronous code needs it most.

**Guard**: per step, a sample that **compiles and runs** — a disagreement of convention is
not visible in the IR, it shows as a crash.

**Where**: `crates/3-codegen/axle_codegen_lowering/src/exceptions/unwind.rs`
(`emit_failure_exit`, the two transports), `crates/3-codegen/axle_codegen_lowering/src/labels/`
(the `i1` of `axle_has_exception`), `crates/4-runtime/axle_runtime/src/ffi/marshal/exception.rs`
(the per-thread probe), `crates/5-stdlib/axle_stdlib/README.md` (the sites that use the probe).
**Docs**: `docs/internal/errors/failure-transport.md` (§ *C frame*, line "Sites
that cannot carry the failure", and *Not started* for the coroutine);
`docs/internal/language/exceptions.md`.
**Repro**: a `try` that calls a C function which calls back Axle code raising an
exception: the resumption after the `throw` crosses the C frame and skips its cleanups.
> **To reconfirm:** the exact repro has not been run; line 44 of
> `failure-transport.md` describes it as silent and false.
**What blocks**: (1) the callees that do not carry the tag (stdlib, `#[axle_native]`
natives, constructors, destructors, `await` / `join` / `spawn`); (2)
the transport of a coroutine frame, which does not survive a suspension (a payload held
across `await` requires a frame field); (3) the abandonment at the C boundary, a decision
not yet taken.
**Size**: L.
**Severity**: medium (the value-carried tag is in place; the rest is a boundary and coroutine
correction).
**Depends on**: §257 (cause of exceptions), §6.12 (strict LLVM-EH), §15.4 (async).

---

### 6.12 Strict LLVM-EH (re-open when inkwell exposes funclets)

Polling MVP for `try`/`catch` is shipped and verified on Windows
MSVC. Strict LLVM-EH (`invoke` / `landingpad` / `resume` + MSVC
SEH funclets) is blocked on inkwell exposing `build_catch_pad` /
`build_catch_switch` / `build_cleanup_pad`. Re-open when those
ship, or when codegen is willing to call `LLVMBuildCatchPad` /
`LLVMBuildCatchSwitch` directly via `llvm-sys`.

- **Where**: `crates/3-codegen/axle_codegen_llvm_kernel/src/builder/values/symbol.rs` (`has_eh_pad`), `crates/3-codegen/axle_codegen_llvm_kernel/src/builder/values/instruction.rs` (`is_eh_pad`), `crates/3-codegen/axle_codegen_lowering/src/exceptions/` (the polling MVP).
- **Docs**: `docs/internal/codegen/` (exceptions polling MVP), `docs/internal/language/exceptions.md`.
- **What blocks**: inkwell does not expose `build_catch_pad` / `build_catch_switch` / `build_cleanup_pad`; the kernel already knows how to recognise funclets, which is not an emission.
- **Guard**: an MSVC test that fails without the funclet (exception propagated through a `finally`).
- **Size**: L.
- **Depends on**: inkwell version, or a direct call via `llvm-sys`.
- > **To reconfirm:** the inkwell version of the current branch has not been checked; the prerequisite stays as described.

### 15.1 Exception capture `!` postfix + `Result<T, E>` / `Option<T>`

Source (retired): `.claude/audit/ (retiré)`. ~9 days.

Add `expr!` postfix that captures a throwing expression into
`Result<T, E>`, with `E` inferred from the inner `!` error set
(consumes the set, so callers don't need their own `!` clause).
Adds `HirExprKind::Capture(Box<HirExpr>)`, `HirType::Result(T, E)`,
`HirType::Option(T)`, plus stdlib `result.axle` / `option.axle`,
plus codegen landing-pad reuse of the polling try/catch machinery.
Gated on PROP-045 (enums with data) and PROP-047 (sub-patterns)
from the syntax-coherence sweep.

**⚠ Design decision required before any HIR/codegen work — this
workstream contradicts the shipped language model.** `docs/internal/language.md`
(the Philosophy section) now states the settled position:
`Option` is `T | null` and `Result` is `T ! E`, both **surface
spellings over the polling exception machinery, not first-class value
types** — "no `Result<T, E>` / `Option<T>` types are synthesised by
sema". `expr!`-capture requires the opposite: a real `Result`/`Option`
*value* the outcome is stored into, i.e. new `HirType` value-type
variants. So the workstream is a language-design reversal, not a pure
addition. It must not be implemented until someone re-decides that Axle
grows value-level `Result`/`Option`; if the settled "spellings only"
position holds, this workstream is closed as *won't-do* and the `expr!`
surface stays reserved-and-rejected (below).

**Groundwork landed (parser reserves the surface).** The `expr!`
postfix is now recognised and rejected with a signposted diagnostic
instead of the generic "expected `;`" a bare trailing `!` produced.
Prefix `!` (logical not, consumed in `parse_prefix`) and `!=` (a single
`NotEqual` token) are untouched; a `Token::Not` reaching the postfix
loop is always a trailing `!`.

**Full implementation trace (when/if the design reversal is approved).**

1. **Lexer** — no change. `!`→`Token::Not`, `?`→`Token::Question` already
   exist; `expr!` is a parser-level postfix, not a new token.
2. **Parser** — replace the reservation with real production: in the
   `parse_expression_bp_inner` postfix loop, on a trailing `Token::Not`
   emit `ExpressionKind::Capture(Box<Expression>)` (new AST variant in
   `axle_ast::expression::mod.rs`, next to `CatchExpr`).
   Binding power: postfix-tight, the slot `PostIncrement` / `PostDecrement`
   hold, tighter than any infix, so `f()! + 1` captures `f()` only. Reject a `Capture` whose inner cannot
   throw at sema, not parse (the parser cannot know the error set).
3. **HIR data** — add `HirExprKind::Capture(Box<HirExpr>)`
   (`axle_hir::expr::mod.rs`) and the two value types
   `HirType::Result(Box<HirType>, Box<HirType>)`,
   `HirType::Option(Box<HirType>)` (`axle_hir_core::ty::mod.rs`). Each new
   `HirType` variant must be threaded through the exhaustive siblings:
   `ty/classify.rs`, `ty/dimension.rs` (layout: a `Result` is a tagged
   `{ i1 tag, union<T,E> }`; an `Option` reuses the `Nullable` layout or
   a `{ i1, T }` tag), `ty/peel.rs`, `ty/tier.rs`, the `HirVisit*`
   walkers, `build/type_id_rewrite.rs`, and — schema-breaking — the
   `axle_hir_exports::HirTypeRef` mirror (append variants at the end,
   bump `CURRENT_SCHEMA_VERSION`, add the `HirType↔HirTypeRef`
   conversions).
4. **Sema** — a new `hir_builder/expr/ctrl/capture.rs` lowerer for
   `ExpressionKind::Capture`: (a) lower the inner expr; (b) read its
   effective error set (the callee's `HirFunction.throws`, or a direct
   `throw`'s class) — reuse the `may_throw` / `throws` plumbing already on
   `HirFunction`; (c) if empty, E-code "capture of an infallible
   expression" (nothing to capture); (d) stamp `expr.ty =
   HirType::Result(inner_ty, error_ty)` where `error_ty` is the join of
   the error set (single family → that class; several → a common
   supertype or a synthesised sum, which is where PROP-045 enums-with-data
   is needed). The capture **consumes** the error set: the enclosing
   function no longer needs those families in its own `!` clause, so the
   E0005 non-silence check (`hir_checks/exceptions/exception_check.rs`) must treat a
   `Capture` as a catch-scope boundary for its inner families (push the
   captured set, pop after). This is the one shared file with the
   exception-ownership world — coordinate.
5. **Codegen** — `HirExprKind::Capture` gains a dispatcher arm
   (`axle_codegen_lowering/src/expr/dispatcher.rs`, exhaustive) routing to a new
   lowerer that reuses the try/catch landing-pad machinery
   (`axle_codegen_lowering/src/exceptions/**`, owned by another agent): emit the inner
   call under a poll/landing-pad, on the ok-path store `{ tag=Ok, value }`
   into the `Result` slot, on the caught-path store `{ tag=Err, exc }`.
   No re-derivation — the error set and result type are read off the
   stamped `expr.ty` (CONV-001).
6. **Stdlib** — `axle/core/result.axle` + `axle/core/option.axle` giving
   `isOk`/`isErr`/`unwrap`/`map`/…; these need `match` sub-patterns
   (PROP-047) to destructure the tag safely.
7. **Tests** — promote the `compile_fail` reservation sample to
   `compile_pass` capture samples (ok-path value, err-path capture, error
   set consumed so the enclosing fn needs no `!`), a `compile_fail` for
   `Capture` of an infallible expr, and a cross-pass invariant that a
   captured error set no longer triggers E0005.

Overlap: step 4 (E0005 catch-scope) and step 5 (landing-pad) touch the
exception machinery owned by the exception-ownership agent — the shared
files are `hir_checks/exceptions/exception_check.rs` and `axle_codegen_lowering/src/exceptions/**`.

- **Where (state verified)**: the reservation exists — `crates/1-frontend/axle_parser/src/messages.rs` (`ERR_POSTFIX_BANG_CAPTURE_UNSUPPORTED`) and `crates/1-frontend/axle_parser/src/expressions/tests.rs` (`postfix_bang_on_identifier_is_rejected_as_capture`). No `Capture` variant is found in `axle_ast` or `axle_hir` (`HirExprKind`, `HirType::Result` / `Option`).
- **Docs**: `docs/internal/language.md` (Philosophy: `Option` = `T | null`, `Result` = `T ! E`), `docs/internal/exceptions/`.
- **What blocks**: a design decision, not code. As long as "spellings only" holds, the workstream is closed as `won't-do` and `expr!` remains rejected.
- **Guard**: the test `postfix_bang_on_identifier_is_rejected_as_capture` holds the refusal; if the decision is taken, the capture `compile_pass` samples listed in step 7.
- **Size**: L (steps 2 to 7).
- **Depends on**: PROP-045 (enums with data), PROP-047 (sub-patterns), `hir_checks/exceptions/exception_check.rs` shared with exception ownership.
- > **To reconfirm:** the phrase "`docs/internal/language.md`" is cited by the entry; `language.md` was not re-read for this citation.

### 257. An exception wrap loses the cause, and nothing converts on propagation

The two gestures that make an error model live day to day are missing, and they compound.

**1. No chaining.** `Exception` has only `message`: `cause` exists neither in the hierarchy
(`axle/lang/lang.axle`, `axle_runtime/axle/`) nor in the runtime. The documented wrap idiom
is therefore a deliberate loss (`docs/public/errors/error-handling.md`: *"the original `IOException` is not
reachable from the wrapper — carry its message in the new one"*):

```axle
catch e : IOException {
    throw ConfigParseException(0, "io error: " + e.message);
}
```

**2. No conversion on propagation.** `?` does not carry a conversion *toward* another error
type: the obligation travels with membership in the set, so going from a `! Io` to a
`! App` requires a `try`/`catch` **per boundary**:

```axle
fn read(p : string) : string ! Io { … }
fn f(p : string) : string ! App { return read(p); }
```

→ `E0005: call to read may raise Io, which is neither caught nor declared…`
(measured). The shortest form that exists is one line —
`return read(p) catch e { throw App(1, "io: " + e.message); };` (measured) — but
it **replaces** instead of converting, so it pays the loss from point 1.

**What this blocks, and it is the real subject.** Without conversion, the only way not to
enumerate an error all the way up is to **widen** the signature. The two safety valves exist
and work (measured): `! Exception`, and `! RuntimeException` which covers the nine classes of
the family under one name — but neither is written in the public pages. A language whose
model exists to carry the type of the failure therefore ends up rewarding `! Exception`,
which destroys it: the loss is in the signature (the downstream `catch` keeps the type —
measured), but it is the signature that documents.

**To close it**: a field `cause : Exception | null` on `Exception`, set by the constructor
(`super(message, cause)`), **and** a sema rule that signals a `catch` that builds an exception
**without** passing `e` to it — otherwise a wrap that carries the context and a wrap that
destroys it remain indistinguishable. The conversion on propagation (`?` + something like
`From`) comes **after** the detection of overload ambiguity (§5.12), and it is the same
prerequisite as §77.

**Independent corollary, to take in the same batch**: `panicMsg` is `: void`, and the
language has no `Never` type, so an invariant assertion cannot hold a value position
(`let v = ok() catch e { panicMsg(…) };` is refused, and a `match` arm must fabricate a
dummy value).

**Guard**: a `compile_pass` that wraps and re-reads the cause across three levels; a
`compile_fail` on a `catch` that builds without passing `e`.

**Where**: `crates/5-stdlib/axle_stdlib/axle/lang/` (the `Exception` hierarchy, without a
`cause` field), `crates/5-stdlib/axle_stdlib/axle/ffi/panic.axle` (`panicMsg`, declared
`: void`), `crates/2-sema/axle_sema_core/src/error/msg/` (the messages of `throws` / `catch`, to be
extended for the rule "catch without passing e").
**Docs**: `docs/internal/language/exceptions.md` and
`docs/internal/errors/failure-transport.md` (the failure model);
`docs/public/errors/error-handling.md` (section *Re-throwing*, which states the loss);
`docs/public/errors/exception-dispatch.md` (*Limitations*).
**Repro**: the `catch e : IOException { throw ConfigParseException(0, "io error: " + e.message); }`
of `docs/public/errors/error-handling.md` — the cause is not reachable. And
`fn f(p : string) : string ! App { return read(p); }` with `read … ! Io` → E0005
(measured on the review page, not re-measured here).
**What blocks**: a `cause` field on `Exception` (without it, nothing to re-read);
the prerequisite of the conversion on propagation is the detection of overload
ambiguity (§5.12), which is also that of §77.
**Size**: M for the field and the catch rule; L for the conversion.
**Severity**: medium (the error model loses the context; the public surface
encourages `! Exception`).
**Depends on**: §5.12, §77, §263.

### 301. Error families "close to the bug" require a declaration

Non-silence is **total**: `xs.removeAt(i)`, `s.substring(0, 1)`, `argAt`
declare `IndexOutOfBoundsException`, so each call site pays a
`! IndexOutOfBoundsException` or a `try` for an error that **cannot occur in a correct
program**. It is the most frequent tax of the language, and it falls on the programmer's bug,
not on a condition.

The proposal is to distinguish **the error type**, not the class of origin:
`IndexOutOfBoundsException`, `ArithmeticException`, `NullPointerException`,
`ClassCastException` do not ask for a declaration; `IOException` / `ParseException` /
`TimeoutException` / user exceptions keep it. It is the Java
*checked / unchecked* distinction, set on the type — simpler and more predictable.

**What blocks it**: nothing mechanical — it is a **decision** that changes the semantics
of every program. The first step, free, is P2 of §257: document the two valves
(`! RuntimeException` covers the family, `! Exception` at a boundary).

**Repro**: `fn f(xs : ArrayList<i32>) : i32 { return xs.removeAt(0); }` → E0005.

**Guard**: a `compile_pass` on a `removeAt` without `!`, and a `compile_fail` that keeps
the declaration mandatory for `IOException`.

**Where**: `crates/5-stdlib/axle_stdlib/axle/collections/arraylist.axle` (`removeAt`:
`! IndexOutOfBoundsException`), `crates/5-stdlib/axle_stdlib/axle/sys/process.axle`
(`argAt`: same declaration), `crates/2-sema/axle_sema_passes/src/hir_checks/` (the declared-set rule, E0005).
**Docs**: `docs/internal/errors/` (E0005); `docs/internal/language/exceptions.md`.
**What blocks**: a semantics decision (distinguish the error type: bug errors do not ask
for a declaration). The first step, without a decision, is the documentation of the two
valves (§257).
**Size**: L.
**Severity**: medium (the most frequent tax of the language; falls on bugs).
**Depends on**: §257, §15.1 (`!` postfix).

---

## Concurrency, async and I/O

Tasks, async, reactor, streams and offload pools: what blocks a carrier, what leaks a registry slot, what is missing from streams.

### §117 — A FIFO's open or close and a destructor's flush hold the carrier 🟠

**What remains is the file's edges**: opening or closing a FIFO, and the flush a
destructor makes. In the body of a task each holds the **carrier** until it
returns, so no other task of that carrier progresses, and a program where the
sister task is the one that would end the wait freezes. A read, a write or a
`flush` call routes through the offload pool (`blocking::call_or`) and parks.

`Condition.waitFor` / `waitForMillis` is a trait with no declarer: without a queue beneath
it, a `signal` would be lost between the release of the lock and the parking; it stays
refusable as long as the lock/condition pair is not addressable.

**Repro**: two tasks on one carrier (`AXLE_CARRIERS=1`), one that opens a named FIFO
for reading, the other that opens it for writing → the second never runs as long as the
first waits. **Missing guard**: this sample, red without the routing of the open.

**Where**: `crates/5-stdlib/axle_stdlib/axle/io/io.axle`,
`crates/5-stdlib/axle_stdlib/native/io/io.rs`,
`crates/5-stdlib/axle_stdlib/native/net/blocking.rs` (`call_or`).
**Docs**: `docs/internal/concurrency/` (parking, `@wait(parks)`, offload).
**Guard**: the FIFO sample described above, red without the routing of the open.
**Size**: M.
**Severity**: 🟠.
**Depends on**: `§139` (offload pool).

### §130 — A `Thread` that is not joined keeps its registry slot forever 🟠

`class Thread` (`crates/5-stdlib/axle_stdlib/axle/concurrent/concurrent.axle:59`)
is the **only** stdlib class with a registry slot that does not declare its
`extern "C" fn __release(self) : void;` — the other eight (mutex, channel,
`StringBuilder`, file streams…) declare it, and the comment that accompanies them says where
it comes from: `drop_insertion` calls it at the death of the binding. Without it, the slot that
`axle_thread_spawn` / `axle_thread_create` took in the thread's task table is released by no one.

**What leaks, and what does not.** `axle_thread_await` (the Rust entry that the stdlib's
`Thread.join` calls) does indeed do `map.remove(&handle)` under the same borrow that decides
(`crates/4-runtime/axle_runtime/src/concurrency/thread/os_pair.rs:187`) — a **joined**
`Thread` leaves nothing. What leaks is the only path that the class's doc presents as normal:
"dropping the handle detaches the thread" (`concurrent.axle:56`). A `Thread` whose binding
dies without `join()` keeps its `TaskEntry::Thread(ThreadHandle<ThreadOutcome>)`
(`crates/4-runtime/axle_runtime/src/concurrency/task/table.rs:74`) — so the
`ThreadHandle`, and the slot — until the end of the process. A program that detaches in a
loop grows without bound.

**Why nothing turned red**, and it is the root of the pattern:
`tools/watchdogs/check_handle_release_is_compiler_owned.sh` holds exactly this rule — "a handle
class declares `__release`" — but it restricts it to `Closeable` classes, because its argument
is that of the `Box`: the slot of a class with `close()` *is* the address of a Rust `Box`, and
releasing it twice is a double `free`. `Thread` closes nothing and its slot is a task-table key,
not a `Box` — so the gate is right to ignore it, and that is precisely why the leak got
through. The mechanism of `Thread` is the same as that of the other eight; the proof that covers
it is not.

**What blocks the closing, and this is where the entry is worth its place.** Writing `__release`
is not enough: there is **no runtime symbol to call**. The `axle_thread_*` family
(`crates/0-base/axle_common/src/abi/symbol.rs:399-403`) carries `THREAD_SPAWN` and `THREAD_CREATE`,
not abandon; and the generic `handles::release::<T>` of the other classes does a
`Box::from_raw`, which on a task-table key is undefined behaviour and not a release. The
closing therefore requires **one more symbol** (`THREAD_ABANDON` or equivalent, the counterpart
of `axle_thread_await` without the `join()`) and its non-vacuity test.

**Open decision, and it is a user-facing one.** The remedy can also be explicit acceptance: the
slot of a detached thread is a thread that still runs, and the cost is bounded by the number of
live detached threads. What is not defensible is the current state — the doc promises
detachment, the code leaks; one of the two lies.

**Guard that would keep it closed**: a sample that detaches N `Thread` and reads the size of the
thread's task table (or, failing a read gate, a count of live entries exposed by the runtime) —
it must stay bounded. Without this gate, the guard is that of the whole class. The
`thread_*.axle` of `tests/samples/compile_pass/concurrency/` exercise the class, but none
detaches without joining — the leak therefore stays out of their reach.

**Where**: `crates/5-stdlib/axle_stdlib/axle/concurrent/concurrent.axle` (`class Thread`),
`crates/4-runtime/axle_runtime/src/concurrency/task/table.rs` (`TaskEntry::Thread`),
`crates/4-runtime/axle_runtime/src/concurrency/thread/os_pair.rs` (`axle_thread_await`),
`crates/0-base/axle_common/src/abi/symbol.rs` (family `axle_thread_*`),
`tools/watchdogs/check_handle_release_is_compiler_owned.sh` (gate restricted to `Closeable`).
**Docs**: `docs/internal/concurrency/` (threads, detachment); `docs/internal/memory/` (release of registry slots).
**Repro**: detach N `Thread` without `join()`; the thread's task table keeps each entry.
**What blocks**: no runtime abandon symbol (`THREAD_ABANDON` or equivalent) exists;
`handles::release::<T>` does a `Box::from_raw` which is undefined on a table key. Open decision:
an abandon symbol, or explicit acceptance and documentation.
**Guard**: the sample that detaches N `Thread` and bounds the size of the table, described above.
**Size**: M.
**Severity**: 🟠.
**Depends on**: none.

### §86 — `axle_mutex_destroy` has no producer 🟢

The runtime FFI, the `HirStmtKind::MutexDestroy` variant and its codegen lowering
exist; the producer side (recognising a binding whose lifetime owns a mutex slot)
is the open hook. No user surface produces such a binding today — `synchronized (lock)`
operates on stable globals or fields — so the runtime registry does not grow. To be
wired the day a user `Mutex<T>` API arrives.

**Where**: `crates/0-base/axle_common/src/abi/symbol.rs` (symbol), `crates/0-base/axle_hir/src/stmt/mod.rs`
(`HirStmtKind::MutexDestroy`), `crates/3-codegen/axle_codegen_lowering/src/stmt/cleanup.rs` (lowering).
**Docs**: `docs/internal/concurrency/` (`synchronized`, lock lifetimes).
**Repro**: none; no producer of `MutexDestroy` exists in sema.
**What blocks**: a user `Mutex<T>` surface that produces a binding owning a mutex slot.
**Guard**: a sema test that makes `MutexDestroy` be produced at the end of life of a `Mutex` binding, red without the producer.
**Size**: S (the producer, once the surface exists).
**Severity**: 🟢.
**Depends on**: the `Mutex<T>` surface (not decided).

### §139 — The offload pool has a ceiling: beyond it, blocking spellings queue up 🟢

**The fd path consumes no worker**: a launched `accept` arms the reactor on the descriptor and the task parks. What takes a worker is a **blocking** spelling — `accept()`, `connect()`, a read or a write made on a stack, a name resolution — and it holds it until the kernel hands control back. The pool grows by one worker when a job finds none free (`coro/offload/pool.rs`), and a surplus worker left idle retires.

**What remains is the ceiling** `OFFLOAD_POOL_MAX`: beyond that many blocking calls the kernel does not return — as many `accept()`s without a client — the next job queues and is served only when a worker frees up, which may never happen. A launched `dnsResolve` goes through the same queue.

**Repro**: `OFFLOAD_POOL_MAX + 1` tasks, each on its own `ServerSocket` with a blocking `accept()` and no client → the last one is never served.
**Guard that would be missing**: a pool-occupancy counter exposed by the runtime, read by a sample after a bounded delay — a queue that grows without draining, rather than a timeout indistinguishable from a legitimate block. A program that serves more blocking peers than the ceiling must give each connection a launched function that needs no stack.

**Where**: `crates/4-runtime/axle_runtime/src/concurrency/coro/offload/pool.rs`
(`OFFLOAD_POOL_MAX`, growth at the line that assigns workers),
`crates/5-stdlib/axle_stdlib/native/net/blocking.rs` (`offload_or`).
**Docs**: `docs/internal/concurrency/` (offload, worker pool).
**Repro**: `OFFLOAD_POOL_MAX + 1` tasks, each on a blocking `accept()` with no client: the last one is never served.
**What blocks**: the ceiling is a design constant; lifting it, or leaving it (a worker freeing up), is not guaranteed for a blocking call the kernel does not return.
**Guard**: a pool-occupancy counter exposed by the runtime, read by a sample after a bounded delay.
**Size**: S (counter); M (if the queue must be bounded differently).
**Severity**: 🟢.
**Depends on**: `§117` (same routing of blocking calls).

### 5.13 Socket streams are handles, and need not be

The failure is now readable: E0610 refuses the pair "a trait that a call dispatches + a handle declarer", whereas the combination surfaced from `module.verify()` naming a mangled symbol and neither the class nor the trait. The refusal is on the **pair** and not on the declaration, because `: Closeable` on `Socket` is legitimate and carries the E0511 leak check.

What remains is to make the refusal moot for the two classes that trigger it. `SocketInputStream` / `SocketOutputStream` are classed as handles by `declares_native_instance_method`, and the reasoning is circular: their only native instance method is `rawHandle`, which exists **only** because the class is a handle (“a handle class *is* its `i64`, so a body cannot name its own receiver”). Their `read` / `readBytes` / `skip` are pure Axle.

What would be needed, measured on the code:

1. `close` is the other native instance method — it moves to a free function `streamClose(handle : i64)` + an Axle wrapper, as `rawHandle` moves to `self.handle`.
2. `Socket.getInputStream` is a native shim that **returns** the class (`handles::register(SocketInputStream::from_shared(...))`, a cloned `Arc<TcpStream>`): as long as it exists, the class is owned by the native side. It becomes `fn getInputStream(self) : SocketInputStream { return new SocketInputStream(socketInputHandle(self)); }` on top of a free function that returns the `i64`.
3. The classes become ordinary heap classes carrying `handle : i64`, and can then declare `: InputStream` / `: OutputStream`.

**The trap to handle at the same time, otherwise it is a silent leak**: a handle class is torn down by `stdlib_handle_teardowns` (the native `close`, called by `drop_insertion` at scope exit). An ordinary heap class is not — the registry entry leaks if nobody calls `close()`. It needs either a destructor, or the teardown mechanism extended to classes that carry a handle in a field.

**Points 1-3 are implementable, and have been** (patch validated, `socket_streams` green). The obstacle that made them pointless — an object built in a stdlib blob carried an RTTI tag that the user's `switch` had never seen, and the program aborted on `vtable drift` — no longer exists: the tag is derived from the class's qualified name (`axle_common::abi::rtti::tag_for_name`), so it is the same in every unit. Point 2 — *“`getInputStream` becomes an Axle body doing `new SocketInputStream(...)`”* — lowers this `new` into `stdlib.bc`, and the stream it yields is dispatchable from user code, which the sample `tests/samples/compile_pass/stdlib/io/stdlib_object_dispatches_in_user_code.axle` guards.

**And the teardown has only one form.** A destructor written in `net.axle` does not work: `HirClassExport` carries no destructor slot and `class_method_names` filters only `__ctor`. So “extending the teardown” and “giving a destructor” are the **same** change: `synth_destructors` gains a cleanup form — a reserved non-throwing instance method on a stdlib class carrying `handle : i64`, resolved by the same `method_tables` that already resolves `CLOSEABLE_RELEASE_METHOD`, and emitted as `HirStmtKind::CloseStdlibHandle`, which `lower_close_stdlib_handle` lowers generically — **codegen does not move**. Idempotence comes from the Axle body (`if (self.handle != 0) { … self.handle = 0; }`), so an explicit `close()` and the teardown compose. The trap: such a class must be stamped `Finalization::UserEffecting` and not the `FieldRelease` that a synthesised dtor receives by default — a socket `shutdown()` is observable, and `FieldRelease` lets a tier skip it.

**And the guard cannot be written the way the entry assumed**: E0511 already refuses “opens and drops a stream without `close()`” at compile time, since both classes implement `Closeable`. A non-leak sample of this form must go around E0511 (stream held in a field, or an `own` parameter), which changes what it proves.

What is **not** a lead: making handle classes dispatchable in general. It would require giving them an object carrying `__type_id` — that is, doing for all of them what points 1-3 do for two, and losing the handle tier that exists so that a stdlib instance is an index and not an allocation.

- **Where**: `crates/5-stdlib/axle_stdlib/native/net/stream.rs` (`__axle_stdlib_net_SocketInputStream_rawHandle`, `__axle_stdlib_net_SocketInputStream_close`: both native methods are present), `crates/5-stdlib/axle_stdlib/axle/net/` (`Socket.getInputStream`), `tests/samples/compile_pass/stdlib/io/stdlib_object_dispatches_in_user_code.axle` (cited by the entry).
- **Docs**: `docs/internal/stdlib/net.md` (“class SocketInputStream : Closeable”), `docs/internal/memory/runtime/destructors.md`.
- **What blocks**: `close` and `rawHandle` remain native in the code; the move to a free function (points 1-2) and the heap classes (point 3) are not in the tree. The entry says “patch validated”: this patch is not the code present.
- **Guard**: `tests/samples/compile_pass/stdlib/io/stdlib_object_dispatches_in_user_code.axle`; a non-leak sample for a stream held in a field (goes around E0511).
- **Size**: M.
- **Depends on**: `synth_destructors` gains a cleanup form `CloseStdlibHandle` (`Finalization::UserEffecting`); to be settled before point 3.
- > **To reconfirm:** the state “patch validated / socket_streams green” is not in the branch; the reproduction must be redone on the current branch.

### 5.9 Async — remaining ergonomic & cooperative work

The single-channel exception model is landed: a bare `try`/`catch`
catches across an `await` (E0722 narrowed), and `Future.timeout(ms)`
throws `TimeoutException` on expiry — the only timeout form (no
value-on-expiry `orElseTimeout`). Docs:
[`transforms/machine-exceptions.md`](../../docs/internal/sema/transforms/machine-exceptions.md).
Open follow-ups:

- **`Future.catch(handler)` combinator** (requested). A NodeJS-style
  `.catch(fn)` that swallows a rejection and yields a default, as an
  alternative to `try`/`catch`. `Future<T>` carries `timeout` and `isAlive`
  alone (`expr/dispatch/calls/intrinsics/task_methods.rs`), so the combinator is new
  builtin surface on the async machinery — and a handler that captures
  has to stay live across the `await` the combinator performs, which a
  capturing closure cannot do (E0734, §3.5). The idiom is `try`/`catch`
  around the `await` / `.timeout()`.
- **Where (`Future.catch`)**: `crates/2-sema/axle_sema_lowering/src/hir_builder/expr/dispatch/calls/intrinsics/task_methods.rs` (`concurrency_method_call`) only handles `timeout` and `isAlive`.
- **Docs**: `docs/internal/concurrency/` (handles, `Future<T>`), `transforms/machine-exceptions.md` (link in the entry).
- **What blocks**: a handler that captures must stay alive across the `await` that the combinator performs — E0734 (§3.5).
- **Guard**: a `compile_pass` `future.catch(...)` without capture, a `compile_fail` for a capturing handler.
- **Size**: M.
- **Depends on**: §3.5 (captures).
- **In-`try` awaits are inline, not cooperatively parked.** An `await`
  inside a `try`/`catch` holds its machine's native stack while it drives
  the loop (other machines still progress; only this one is pinned).
  Bounded by try-nesting depth; correct, but a fully-cooperative version
  would segment the try body with a frame-stored handler state.
- **Still gated** (all by E0721/E0722): `await` in a loop (`for await`
  needs CFG conversion), `await` in `defer`/`synchronized`, `await` in a
  `try` carrying a `finally` or a `try`-with-resources (the cleanup would
  have to replay on the suspend/resume edges).

### 15.4 Async follow-ups — reactor, scheduler, lifted gates

The two-backing surface is shipped: `spawn` → `Future<T>` (`await` /
`.isAlive()`), `async fn` → `Future<T>` (same two), `Thread` → `Thread`
(`.join()` / `.isAlive()`), real coroutine
state machines (`hir_passes/concurrency/machine_lowering`, runtime pump in
`coro/`). Remaining, in rough order of value:

- **Reactor refinements.** The event loop waits on the OS event queue
  (epoll / kqueue / event ports / IOCP behind `concurrency/coro/io_poller.rs`),
  and the multi-loop substrate is in place (`TaskTable`, `Poller`, `ARMED`
  and `EVENTS` are thread-locals; `spawn` of an `async fn` drives a
  coroutine on the spawned task's own loop). One lever left: a loop can only
  serve the sockets it accepted itself, so an N-core server still needs an
  accept fan-out over `SO_REUSEPORT` or a hand-off channel. (The offload pool's
  ceiling is §139.)
- **Lift the MVP structural gates** as the machine grows: E0721
  awaits-in-loops (needs CFG-level state conversion), E0722
  await-in-try/defer/synchronized (needs suspension-aware cleanup
  scopes).
- **Unbounded awaited-recursion accept loop leaks frames.** The
  documented E0721 workaround (`async fn serve() { await accept();
  ...; await serve(); }`, no base case) never releases a parent's
  frame until its recursive callee resolves — for a real "forever"
  server this is an unbounded frame chain, one per historical
  connection, for the process's lifetime. Needs either a tail-call-style
  frame reuse for self-recursive async fns (mirror of `self_tail_call`
  TRE for the sync world) or an explicit doc caveat against using this
  pattern for a long-running service until measured.
- **No work-stealing across loops.** Each thread owns its `TaskTable` and
  reactor. A stackful task is placed once, before it runs (the injector and
  the deference rule), and a coroutine stays on the loop that minted it; after
  that nothing rebalances: a loop holding the slow connections stays slow while
  a sibling idles. Moving a task that has already run is the second switch the
  carrier model forbids (`carrier_registry::Registry::build`'s doc).
- **Awaits inside lazy operands** (`&&` / `||` / `??` rhs, ternary /
  match-expression arms): `normalize` deliberately does not hoist
  through short-circuit positions; gate or implement.
- **Eager-IO short-circuit** — when `register_io_eager` resolves an IO
  instantly (loopback sockets, data already buffered), the state machine
  still yields back to the event loop and costs a full extra round before
  state_n+1 can consume the result. Root cause: the codegen always emits
  "call IO, transition to state N+1, return" — it never checks "is the
  IO already done? if so, continue inline". Fix: in `machine_lowering`, if
  the IO future handle points to a Done entry at the re-entry guard site,
  elide the yield and fall through to the consuming state. This would
  reduce `await`-overhead from 2 rounds to 0 for instantly-resolved IOs,
  the dominant cost in the HTTP bench (3 IOs per request × 2 rounds = 6
  event-loop rounds that could be 0). Tracked because it requires a
  sema+codegen change, not a runtime change.
  - **Where**: `crates/4-runtime/axle_runtime/src/concurrency/coro/io.rs` (`register_io_eager`: the single inline attempt already in place on the runtime side), `crates/2-sema/axle_sema_passes/src/hir_passes/concurrency/machine_lowering/` (the yield at state N+1).
  - **Docs**: `docs/internal/concurrency/io-reactor.md` (“Registration”), `docs/internal/concurrency/` (async lowering).
  - **What blocks**: the runtime half exists; what remains is the re-entry guard in the state machine (“IO already Done → continue without yield”), which is a sema+codegen decision.
  - **Guard**: a `compile_pass` of an `await` on a ready socket, with a count of event-loop rounds.
  - **Size**: M.
  - **Depends on**: `machine_lowering`.
  - > **To reconfirm:** the exact meaning of “`register_io_eager` is not enough”; the state guard was not seen in `machine_lowering`.
- **Liveness-minimised frames** — `machine_lowering/frame/layout.rs` hoists
  every local; a first-use..last-use vs await-position interval walk
  shrinks the frame (trait ready: `frame_resident` set).
- **Cancellation / drop of an unconsumed handle** — a never-consumed handle
  leaks what its backing holds: a coroutine frame, a stackful task's owned
  result (§280), a `Thread`'s table row (§130).
- **Sharpen `may_throw`'s conservative Await taint** — an `await` taints its
  enclosing function with more than the awaited handle can actually raise.
  An exception crossing a handle propagates on its own (the settled row's
  `StashedException`, re-raised at the consume), so the taint is the whole
  residual.
- **`async { }` blocks / async lambdas** — gated E0701/E0700 on the
  closure-capture infrastructure (§3.5).
- **Codegen contract hardening** (no current defect): sema could stamp the
  peeled `result_ty` on the spawn payload so `spawn.rs` reads a field
  instead of matching `Future<T>`; `machine_lowering` shares the
  `inline_trivial` flag with inlining (a dedicated flag would decouple
  them).

- **Where (15.4, remaining bullets)**: `crates/2-sema/axle_sema_passes/src/hir_passes/concurrency/machine_lowering/` (`frame.rs`: all locals hoisted, “`frame_resident`” not found); `crates/4-runtime/axle_runtime/src/concurrency/coro/` (reactor, `TaskTable`, `Poller`); `crates/2-sema/axle_sema_passes/src/hir_checks/` (`may_throw`, E0721 / E0722).
- **Docs**: `docs/internal/concurrency/` (`io-reactor.md`, handles, `Future<T>`), `docs/internal/sema/transforms/machine-exceptions.md`.
- **What blocks**: (1) multi-loop reactor: `SO_REUSEPORT` or a hand-off channel, not built; (2) E0721 / E0722: suspension CFG, not built; (3) async recursion without a base case: TRE-style frame reuse, not built; (4) no work-stealing: an architecture decision for the carrier (`carrier_registry`); (5) `await` in lazy operands: `normalize` does not hoist through short-circuit positions; (6) minimal-liveness frames: not built; (7) never-consumed handle: leak of frame / result / `Thread` row (refers to §280 and §130); (8) `may_throw` over-approximated by the `await`: residual = `StashedException`; (9) spawn contract form: `Future<T>` matched instead of a field.
- **Guard**: one test per bullet (`compile_pass` / `compile_fail` E0721, E0722; a test of `may_throw`).
- **Size**: (1) M; (2) L; (3) M; (4) L (decision); (5) M; (6) M; (7) M; (8) S; (9) S.
- **Depends on**: (7) §280 and §130; (2) and (5) §5.9.
- > **To reconfirm:** (6) “`frame_resident`” was not found; the absence is inferred, not read; (8) the wording “the whole residual” still needs rereading.

---

## Standard library and native → Axle migration

What the stdlib does not expose yet, what remains native, and what blocks the migration to pure Axle.

### 3.1 Why it matters

Native code is opaque to Axle analyses:

- Escape analysis can never promote a `HashMap` to the stack or
  put it in an arena — sema sees only an `i64` handle.
- Collections allocate through `std::alloc`, not
  `axle_arena_allocate` / `axle_shared_alloc`. `arena_reset()`
  frees zero bytes of collection storage.
- Every `map.put` pays an FFI boundary + the collection's own
  `Mutex`. A `Vec` operation that should be inline is a foreign
  call.

The original design intent — *small native footprint
(libc + alloc) + everything else in Axle* — is the right shape;
collections drifting native is the regression to undo.

### 3.2 What blocks pure-Axle collections (LANGUAGE features)

- **Dynamic raw alloc on the Axle side.** Static `i32[N]` works, and the
  dynamic-size allocation is shipped: `new T[n]` is a sema-produced
  `HirExprKind` typed `Array { size: Dynamic }` (`crates/0-base/axle_hir/src/expr/kind.rs`).
  Indexing a raw pointer is no longer part of what blocks this — `p[i]` reads
  and writes through `ptr<T>`. What is still missing is producing an
  offset pointer to store or pass: `p + n` is an E0001, and the decision
  behind it is `§70`. Residual: grow + memcpy on this dynamic array
  (`array_idioms`, test `test_growth_copy_into_a_fresh_array_is_one_checked_copy`).
  - **Where**: `crates/0-base/axle_hir/src/expr/kind.rs`, `crates/2-sema/axle_sema_passes/src/hir_passes/idioms/array_idioms/mod.rs`.
  - **Docs**: `docs/internal/memory/tiers/dynamic-arrays.md`, `docs/internal/memory/` (ptr).
  - **What blocks**: `ptr<T>` is not first-class (§70).
  - **Guard**: a `compile_pass` of grow via `new T[n]` + copy; the `compile_fail` for `p + n` (E0001) remains to be confirmed.
  - **Size**: S (reduced to grow alone).
  - **Depends on**: §70.
- **`T[]` truly generic.** Phase 3 mono works for methods on
  generic classes but not for array types — `T[N]` where `T` is a
  type parameter degrades. Need codegen-aware specialisation for
  array element types.
  - **Where**: `crates/2-sema/axle_sema_lowering/src/hir_builder/stdlib_class/instantiate/fuse_entries/mod.rs` (`type_param_array`).
  - **Docs**: `docs/internal/stdlib/collections.md`.
  - **What blocks**: a `T[]` field over a type parameter is recognised by `type_param_array` for the template classes; the degradation of `T[N]` remains to be reproduced on a user case.
  - **Guard**: a `compile_pass` of a generic `class` with a `T[N]` field.
  - **Size**: M.
  > **To reconfirm:** the degradation described is not reproduced; `type_param_array` suggests an existing route.
- **Heap array-local teardown — remaining edges (memory-safe leaks / Phase 2).**
  The nominal case is in place (a heap-backed array local types `HeapOwned<elem>`
  and emits `FreeArray` with the per-slot cleanup, balanced by a `RefcountInc`
  on each `arr[i] = shared` store). Still open:
  - **Huge / header-less `ArrayRepeat` owning-element buffers** keep the
    cleanup-less `DropArray` and leak their elements. `HirStmtKind::DropArray`
    carries `{ ptr, has_header, free_size }` and no per-element disposition; the
    unified tier+header+per-element teardown (add `element_cleanup` to
    `DropArray` and a tier-aware base free over the existing
    `abi::symbol::HUGE_FREE`) is the remaining L effort.
    - **Where**: `crates/3-codegen/axle_codegen_lowering/src/alloc/free.rs` (`lower_drop_array`),
      `crates/3-codegen/axle_codegen_lowering/src/alloc/array_free.rs` (`FreeArray` with `element_cleanup`, already in place).
    - **Docs**: `docs/internal/codegen/lowering/memory/lifecycle.md` (“Three entry points to `emit_buffer_free`”), `docs/internal/memory/tiers/dynamic-arrays.md`.
    - **What blocks**: `DropArray` has no `element_cleanup` field; the `FreeArray` route already carries it, so the work is to unify the two routes, not to invent the cleanup.
    - **Guard**: a `compile_pass` with `ArrayRepeat` of `Shared` elements beyond the huge-tier threshold, checking the release count (sample to be written; the exact sample has not been verified).
    - **Size**: L.
    - **Depends on**: none; `HirStmtKind::DropArray` is carried by `axle_hir`, so a schema bump if the form is serialised (to reconfirm).
    > **To reconfirm:** `lower_drop_array` may already handle an `ArrayRepeat` with owning elements through another route; the announced leak has not been reproduced.
  - **Value-position block tail store** (`{ …; arr[i]=p }`) pops an empty scope
    in `finalize_block_tail` (`walker_ops`) — owning locals in a block-tail
    position are never flushed (pre-existing, any owning local).
    - **Where**: `crates/2-sema/axle_sema_passes/src/hir_passes/memory/drop_insertion/walk/block_tail.rs` (`finalize_block_tail`), `.../drop_insertion/walk/walker.rs` (`rewrite_block`).
    - **Docs**: `docs/internal/sema/transforms/drop-insertion.md` (“Value-position blocks”).
    - **What blocks**: closing the tail block does not flush the owning locals (the name `walker_ops` in the entry is stale: the function lives in `block_tail.rs`).
    - **Guard**: a `compile_pass` `{ …; arr[i] = p }` whose leak is visible in the release count.
    - **Size**: S to M.
    - **Depends on**: `drop_insertion`.
    > **To reconfirm:** the doc of `finalize_block_tail` now describes flushing the fall-through exit; the `arr[i] = p` case in value position has not been replayed.
  - **`stack`-promoted class with a destructor** (`stack Holder()`) gets no
    `StackDtor`, so its array field + buffer leak (pre-existing).
    > **To reconfirm:** `drop_insertion/bindings/classify.rs` (`stack_alloc_class_with_dtor`) already pairs a class `StackAlloc` with a destructor with a `StackDtor`; the array field of `Holder` is not verified (does `synth_destructors` release it?). If the case is closed, delete the bullet.
  - **`removeAt` / `set` / overwrite** of a `Shared` slot needs a paired dec on
    the displaced element (Phase 2); the append path is sound.
    - **Where**: `crates/3-codegen/axle_codegen_lowering/src/mem/reclaim_slot.rs` (`lower`, release of a single slot with `ArrayElementCleanup`), `crates/2-sema/axle_sema_lowering/src/hir_builder/stdlib_class/instantiate/element_ownership.rs`.
    - **Docs**: `docs/internal/memory/tiers/dynamic-arrays.md` (“Refcount on element assignment”).
    - **What blocks**: `reclaim_slot` exists; what remains is whether `ArrayList.removeAt` / `set` invoke it for the displaced slot.
    - **Guard**: a `compile_pass` that overwrites a `Shared` slot and checks the release of the previous one.
    - **Size**: M.
    > **To reconfirm:** the presence of `reclaim_slot` indicates partial work; the `removeAt` path has not been read.
- *Remaining surface-safety follow-ups:* (a) a named bounds-checked
  `Buffer` resource over `u8[]`; (b) induction-range bounds-check
  elision for dynamic `T[]` (parity with raw `unsafe` on provable
  loops).
  - **Where**: (a) no `class Buffer` in `crates/5-stdlib/axle_stdlib/axle/` (search returned nothing); (b) `crates/2-sema/axle_sema_passes/src/hir_passes/idioms/array_idioms/mod.rs`.
  - **Docs**: `docs/internal/sema/` (bounds elision), `docs/internal/stdlib/`.
  - **What blocks**: (a) nothing has been written; (b) bounds elision on dynamic `T[]` falls under `relational`/`dataflow`, to reconfirm.
  - **Guard**: (a) a `compile_pass` of a bounded `Buffer`; (b) an induction bench with a count of checks.
  - **Size**: (a) M; (b) M.
  - **Depends on**: §70 for (a) if the buffer exposes a pointer; none for (b).
- **`hashCode(t: T)` generic.** Hashing an arbitrary `T` from pure Axle
  is still impossible: the shipped `@derive(Hashable)` synthesises
  `hashCode()` only for a concrete class whose fields are `i64`-castable
  (`crates/1-frontend/axle_parser/src/declarations/derive/hashable.rs`,
  `derive_hashable`), not for a type parameter.
  - **Where**: `crates/1-frontend/axle_parser/src/declarations/derive/hashable.rs`,
    `crates/2-sema/axle_sema_lowering/src/hir_builder/stdlib_class/instantiate/element_ownership.rs`.
  - **Docs**: `docs/internal/stdlib/collections.md`.
  - **What blocks**: the type parameter `T` has no dispatched `hashCode`; no `Hashable` trait bounding `T` yet exists for generic collections.
  - **Guard**: a `compile_pass` that hashes a generic key via `HashMap<T>`, and a `compile_fail` for a non-hashable `T`.
  - **Size**: M.
  - **Depends on**: §5.11 (trait bounds on `T`).

Until those land, pure-Axle data structures are restricted to
concrete-dim wrappers (`IntList` on `i32[N]`, etc.). The generic
`ArrayList<T>` necessarily routes through Rust.

**Note**: Phase 3 FFI monomorphisation (codegen mangling + per-T
Rust impls) is **landed** — sema clones methods per T, codegen
lowers via the standard FunctionId path, and the Rust side ships
`__axle_stdlib_collections_<Class>_<dim>_<method>` symbols for
i32/i64/f64/string. `tests/samples/compile_pass/stdlib/collections/generic_arraylist.axle`
exercises it end-to-end. The blocker for Axle-pur collections is
**not** mono — it's the language features listed above.

### 3.3 Migration state — what is pure Axle, what stays native

The "no language extension needed" tranche is fully migrated:
`core/{ascii,bits,bytes,checks,util}`, `text/{checksum,version,escape,
hashing,encoding}`, `io/path` (over the `axle_rt_*` fs shims) are pure
`.axle` with no `native/` directory — `std/io` is pure Axle over
`std/ffi/libc/fs` plus the `axle_libc_stdin` runtime shim. The socket
waits (`Socket.connect` / `read` / `write`, `ServerSocket.accept`) live in
`native/net/{connect,socket_wait,server_socket}.rs`; no *file* wait has a
suspend form (`readFileAsync` / `writeFileAsync` are not implemented).
Remaining native surface (195 `#[axle_native]` exports across 22 files) and why:

- `native/concurrent/` (locks, channels, atomics, latch, `Async` facade) —
  each shim over a primitive of `axle_runtime::sync`; stays native by
  design.
- `native/net/` (socket, server socket, stream, dns, inet, async socket IO) —
  syscalls; gated
  on the §3.4 syscall layer for cleanup, not migration.
- `native/sys/` (process, subprocess, sys) and its sibling
  `native/system/log.rs` — OS boundary.
- `native/numeric/` (math shims, random) — libm transcendentals ride
  `ffi/libm.axle`; the RNG stream is native state.
- `native/text/` (regex, text, uuid) — `json`'s validator migrated to
  pure Axle (`__jsonParse*` recursive descent over byte indexing in
  `axle/text/json.axle`; only `jsonF64ToString` stays native for exact
  IEEE-754 formatting) — proof that a pure-algorithm parser needs
  neither dynamic alloc nor generics, just recursion (already
  supported, `functions/edge_mutual_recursion_even_odd.axle`). `regex`
  is **not** a parallel case and is permanent-native by design (matches
  §15.6's verdict): `native/text/regex.rs` wraps the Rust
  `regex` crate's full Thompson-NFA engine plus its Unicode
  property/case-folding tables — re-implementing that in Axle is not a
  bounded-buffer recursive-descent problem like JSON's validator, it is
  a second production regex engine, and dynamic alloc + generics alone
  would not make Unicode-correct character classes (`\p{L}`, case-fold
  matching) any less of a from-scratch undertaking. `text`'s remaining
  native primitives are Unicode/IEEE boundaries kept on purpose (see
  §3.3's stdlib-native-to-axle-migration recipe); uuid needs the random
  stream.
- `handles.rs`, `errors.rs` — the handle registry + exception plumbing
  every handle class shares.

Migration recipe (per module, when unblocked): re-implement in
`.axle` over `std/core/bytes` + `std/ffi/*` primitives, drop the
`native/*.rs` file, verify `build.rs::validate_coherence`, run the
module's compile_pass samples.

- **Where**: `crates/5-stdlib/axle_stdlib/native/` (`numeric/`, `sys/`, `system/log.rs`, `net/socket_wait.rs` verified present), `crates/5-stdlib/axle_stdlib/axle/`.
- **Docs**: `docs/internal/stdlib/` (pages per module), `docs/internal/stdlib/concurrent.md`.
- **What blocks**: `numeric/random`, `sys/*`, `system/log` wait on the syscall layer (`numeric/math` is pure Axle but for a four-line constructor factory, §1045) (§3.4); the rest is declared permanently native (§15.6).
- **Guard**: `check_staticlib_set_is_complete.sh` and the `compile_pass` samples of the migrated module.
- **Size**: M per module.
- **Depends on**: §3.4, §15.6.
- > **To reconfirm:** `readFileAsync` / `writeFileAsync`: the “Limits / Uncabled” table of `stdlib/concurrent.md` was not read in full; the absence is taken from the text, not re-verified.

### 3.4 Mid-term enabler: `axle_runtime::syscall` layer

Pre-condition to migrating IO / Process / Time off ad-hoc
`std::fs` / `std::process` calls into a unified surface. Even
before any Axle-side pure rewrite, this consolidates dispersed
Rust code into one cross-platform shim layer.

Shape:

```rust
// crates/axle_runtime/src/syscall/mod.rs (NEW)
pub mod fs;       // open, read, write, close, fstat, …
pub mod process;  // getpid, getppid, exec, spawn, env_get, …
pub mod time;     // monotonic_now, system_now, sleep_ms, …
pub mod net;      // socket, bind, connect, send, recv, getaddrinfo, …
```

Each `pub fn` returns `Result<T, std::io::Error>` (caller raises
the Axle exception with the message) or a sentinel for
void-throwing patterns. `#[cfg]`-bridge POSIX / Windows.

Immediate benefit: `axle_stdlib::native::sys::process.rs`,
`axle_stdlib::native::net::socket.rs`, etc. stop mixing platforms inline
and route through `axle_runtime::syscall`.

- **Where**: `crates/4-runtime/axle_runtime/src/` (no `syscall/` folder: the search finds only `concurrency/sync/platform/unix*.rs` and `concurrency/coro/io.rs`); targets `crates/5-stdlib/axle_stdlib/native/sys/process.rs`, `native/net/socket.rs`.
- **Docs**: `docs/internal/runtime/` (runtime pages), `docs/internal/concurrency/` for the poller.
- **What blocks**: nothing is built; the split `fs / process / time / net` remains a proposal.
- **Guard**: a unit test per `syscall::*` shim returning `Result`; `check_staticlib_set_is_complete.sh` unchanged.
- **Size**: M.
- **Depends on**: prerequisite of §3.3 (migration of the `sys/`, `numeric/` modules).

### 3.7 Pure-Axle (regular/heap) stdlib classes

A field-bearing stdlib class comes in two shapes, decided in
`hir_builder::stdlib_class::synthesize`:

- **Native handle class** — methods are `extern "C" fn` (`is_native`). `new C()`
  lowers to the native factory `__axle_stdlib_<stem>_C_new`, methods to
  `__axle_stdlib_<stem>_C_<m>(handle, …)`, the instance is an `i64` handle.
  (Collections, regex, locks, …)
- **Regular heap class** — at least one method has an Axle body
  (`is_native == false`, compiled into `stdlib.bc`). Not added to
  `stdlib_handle_classes`, so the instance is a heap struct pointer; `new C()`
  runs the standard `lower_alloc` + `invoke_ctor` path, and the ctor is an
  **extern Constructor** (`register_external_ctor`) bound to the `__ctor`
  symbol `stdlib.bc` exports. Methods need no special handling —
  `synthesise_native_fn` already emits the matching mangled extern, which the
  linker resolves against the compiled body. `StringBuilder`
  (`axle/text/text.axle`) is one such class (UTF-8 byte buffer; samples
  `stringbuilder*.axle` cover basic / typed-append / chaining / UTF-8); the
  `io/*` classes are the others.

Two supporting points: (a) `axle_stdlib/build.rs::rewrite_stdlib_names`
mangles a non-generic `Class::__ctor` (`::` separator) through `mangle_method`
so the extern symbol matches; (b) `stdlib_class::type_ref::lower_type_ref`
collapses a doubled `HeapOwned` — a class name already resolves to
`HeapOwned(User)`, so a metadata `HeapOwned<Class>` return type must not stack
a second wrapper (else chained calls see `Class**`).

Caveat (teardown): a raw `i64`/`ptr` buffer field is not freed by
`synth_destructors` (only `T[]`/`HeapShared`), so such a class needs an explicit
`dispose()`/`close()` — same as the native handle it replaces. Generic
regular-heap stdlib classes (collections) are not yet wired — the ctor/method
mangling would need the generic-instance path; non-generic classes
(`StringBuilder`, the `io/*` classes) are supported.

- **Where**: `crates/2-sema/axle_sema_lowering/src/hir_builder/stdlib_class/synthesize.rs` (`materialise`), `crates/2-sema/axle_sema_passes/src/hir_passes/memory/synth_destructors/field_cleanup.rs` (`owned_field_cleanup`), `crates/5-stdlib/axle_stdlib/axle/text/text.axle` (`StringBuilder`).
- **Docs**: `docs/internal/sema/lowering/stdlib-class-synthesis.md` (“Class shapes”), `docs/internal/memory/runtime/destructors.md` (“Synthesised destructors”).
- **What blocks**: (1) a raw `i64`/`ptr` field is not released by `owned_field_cleanup` (which recognises only fields that own an allocation); an explicit `dispose()`/`close()` is needed; (2) generic collections in a regular heap class are not wired (ctor / method mangling for a generic instance) — to reconfirm.
- **Guard**: a `compile_pass` of `StringBuilder` (samples `stringbuilder*.axle`); a test of an unreleased `i64` field to be written.
- **Size**: M.
- **Depends on**: §3.2 (generics) for the collections part.
- > **To reconfirm:** the class `exception-heap` cited in `stdlib-class-synthesis.md` is not mentioned in this entry; the wiring of generics was not reproduced.

---

### 11.2 Stdlib modules outstanding

- **IO — shipped, one gap remains.** `trait InputStream` / `OutputStream`
  (`axle/io/io.axle`) + concretes `File` / `FileInputStream` /
  `FileOutputStream` / `ByteArrayInputStream` / `ByteArrayOutputStream` /
  `BufferedReader` / `BufferedWriter` / `PrintWriter` / `Scanner` all ship;
  a `fn drain(s : InputStream)` dispatches polymorphically against any
  concrete stream today (trait dispatch on a *by-value trait parameter*
  works — the outstanding gap is narrower: **`BufferedInputStream` /
  `BufferedOutputStream`** (wrapping *any* `InputStream`/`OutputStream`,
  not just a file) need a trait-typed `own`/`shared` *field*, blocked per
  §83 (a trait-typed field does not carry ownership).
- **Net layer — shipped except the enum.** `class InetAddress`, `HttpClient`
  and its `HttpRequest`/`HttpResponse` builders all ship (`axle/net/http.axle`,
  `axle/net/httpcall.axle`, `axle/net/httpreq.axle`).
  `HttpClient.request(url)` yields an `HttpRequest` whose setters (`header` /
  `query` / `timeoutMillis` / `applying`) chain and whose verbs (`get` / `head`
  / `delete` / `options` / `post` / `put` / `patch` / `postJson` / `putJson` /
  `patchJson`) send it — the verb *is* the method, so there is no
  `enum HttpMethod`-typed builder to modernise. Blocked per §84 (enum
  modernization — native-handle-class declaration-side lowering).
- **Concurrent — partially shipped.** `ReentrantLock` / `Condition` /
  `AtomicI32` / `AtomicI64` / `AtomicBoolean` / `CountDownLatch` ship
  (`axle/concurrent/concurrent.axle`).
  Still missing: `Executors` factory, `AtomicReference<T>` (gated on
  generics + a reference-typed atomic slot).
- **Date / time — `LocalDateTime` shipped, `ZonedDateTime` not started.**
  `LocalDateTime`-equivalent formatting/component/arithmetic functions over
  `i64` millis ship (`axle/time/datetime.axle`, Hinnant's algorithm, no
  chrono dep) — `DayOfWeek` stays deferred (§84, low value vs the 7-branch
  facade boilerplate). `ZonedDateTime` (timezone-aware) not started.
- **`std/json` — no value/type model.** `validate` is pure Axle
  (`axle/text/json.axle` `__jsonParse*` recursive descent over byte indexing;
  only `jsonF64ToString` stays native for exact IEEE-754 formatting), but a
  `JsonValue` tree needs the same dynamic-alloc + generics enablers as §3.2.
- **Upcoming modules** (not started) — `std/crypto`, `std/db`. A pending reference already awaits them: `axle/text/checksum.axle` points the reader to `std/crypto`.
- **`Result<T, E>`** Rust-like — not urgent (`T | null` and `T ! E` cover 80 %). See §15.1: it would be a reversal of the shipped model, not an addition.

- **Where / verified state** (search of `crates/5-stdlib/`):
  - `BufferedInputStream` / `BufferedOutputStream`: absent.
  - `Executors`, `AtomicReference`: absent; `ReentrantLock`, `Condition`, `AtomicI32` present in `crates/5-stdlib/axle_stdlib/axle/concurrent/`.
  - `ZonedDateTime`: absent; `LocalDateTime` present in `axle/time/datetime.axle`.
  - `std/json`: `validate` in pure Axle (`axle/text/json.axle`), no `JsonValue` model.
- **Docs**: `docs/internal/stdlib/io.md`, `docs/internal/stdlib/concurrent.md`, `docs/internal/stdlib/time.md`, `docs/internal/stdlib/text.md`.
- **What blocks**: `BufferedInputStream` requires a trait-typed `own`/`shared` field (§83); `AtomicReference<T>` awaits generics (§3.2) and a reference-typed atomic slot; `ZonedDateTime` has no timezone database; `JsonValue` awaits dynamic allocation and generics (§3.2).
- **Guard**: a `compile_pass` per added class; `Executors` has no guard before its design.
- **Size**: M (`Buffered*`); L (`ZonedDateTime`, `JsonValue`); S (`Executors` minimal, to be designed).
- **Depends on**: §83, §3.2, §84 (enum HttpMethod).
- **Upcoming modules** (`std/crypto`, `std/db`): not started; no trace in `crates/5-stdlib/`.
- **`Result<T, E>`**: a design decision tied to §15.1, not a code entry.

### 20. Unsigned integers — missing stdlib surface

The language is shipped (types, operators, casts, E0037/E0038, SIMD lanes,
generics). What is missing is stdlib, performance and proof:

- **Formatting / parsing by base** — `axle/text/boxing.axle` ships the full family
  (`__formatBinary` / `__formatHex` / `__formatOctal`, `parseI32Base` /
  `parseI64Base`, base 2..=36) but **signed only**: no unsigned variant, and
  the width / padding remain private parameters of the formatters, not exposed.
  > **To reconfirm:** `boxing.axle` now carries a per-base rendering of unsigned values
  > (`__u32ToHex`, `__u32ToBin`, section “u8 / u16 / u32 / u64 — radix rendering”);
  > only the *parsing* by unsigned base is confirmed absent (`parseI32Base` / `parseI64Base`).
- **`nuw`** — `IntWrapFlags::NUW`
  (`axle_codegen_llvm_kernel/src/builder/operators/flags.rs`) has no consumer beyond its own tests; the only production site passes `NSW`
  (`axle_codegen_lowering/src/expr/casts.rs`). The `nuw` of the loop induction goes through a parallel mechanism
  (`InductionNuw` + `LLVMSetNUW`, `loops/range/latch.rs`). Wiring the first one requires a
  `NarrowingFit::UnsignedValue` variant and the proof that goes with it.
- **`relational::width_stamp`** — projects to `NarrowingFit::SignedValue`
  (`relational/dataflow/width_stamp.rs`), the only non-`Unknown` variant of
  `NarrowingFit` (`axle_hir_core/src/verdict/arithmetic/signedness.rs`), and on an unsigned source
  codegen therefore ignores the stamp. A lost `nsw` on a `zext (trunc x)` round trip:
  a performance gain, not a correction.
- **Divergence of SIMD path validation** — `parse_simd_sugar`
  (`axle_parser/src/types.rs`) validates `lanes ∈ {2,4,8,16,32,64}` where
  `parse_simd_vec_name` (`axle_sema_lowering/src/hir_builder/types/names.rs`) validates
  `total_bits ∈ {64,128,256,512}`, so `i8x2` passes one and not the other, and
  `i64x64` the reverse. The two also split the name differently
  (`split_once('x')` against `rsplit_once('x')`).
- **Where (section 20)**: `crates/2-sema/axle_sema_lowering/src/hir_builder/pre_passes/global_const_literals.rs` (`fold_int_literal`, the fallback for an integer literal), `crates/3-codegen/axle_codegen_llvm_kernel/src/builder/operators/flags.rs` (`IntWrapFlags`, `nuw`), `crates/5-stdlib/axle_stdlib/axle/numeric/math.axle` (`i32Max` etc.), `crates/5-stdlib/axle_stdlib/axle/text/boxing.axle` (signed formatting), `crates/1-frontend/axle_parser/src/types.rs` (`parse_simd_sugar`), `crates/2-sema/axle_sema_lowering/src/hir_builder/types/names.rs` (`parse_simd_vec_name`).
- **Docs**: `docs/internal/stdlib/numeric.md`, `docs/internal/stdlib/text.md`, `docs/internal/simd/`.
- **What blocks**: the `.axle` surface for unsigned values (parse, format, constants); unsigned file-level `const` (`fold_int_literal`, the fallback for an integer literal in `global_const_literals.rs`, to be reread for unsigned widths); `nuw` with no production consumer (the only site passes `NSW`); divergence of the two SIMD validators.
- **Guard**: the `compile_pass` of unsigned constants at the bounds proposed above; a `compile_fail` for `const X : u8 = 256;`; a coherence test of the two SIMD validators on `i8x2` and `i64x64`.
- **Size**: S (constants); M (unsigned formatting); S (`nuw`, but requires `NarrowingFit::UnsignedValue` and its proof); S (SIMD).
- **Depends on**: `nuw` depends on the proof of `relational`.
- > **To reconfirm:** the `const SEED : u32` of the entry has not been replayed; `fold_int_literal` (`global_const_literals.rs`) has not been reread line by line. `LANGUAGE_REVIEW_03` (audit) says that the receiver gate admits the four unsigned widths: to be verified before any reduction.

### 15.6 Stdlib Rust→Axle migration — detailed plan

Long-term, gated on §3.2 language blockers. (The standalone migration
audit was retired as substantially landed — the `@link(symbol = …)` / `ptr` /
`unsafe` blockers all shipped and `core/*`, `text/*`, `io/*`,
collections, `StringBuilder` are pure Axle.) The live tracking is
§3.3 here (per-module state: what is pure Axle, what stays native) and
§3.7 (pure-Axle stdlib classes). What still has a live `native/*.rs`:
`numeric/random` (and the `numeric/math` constructor factory), `sys/{process,subprocess,sys}`, `system/log` —
each migrates onto the §3.4 syscall layer when reached. Permanent-native
(design decision, not pending): `regex`, the Unicode/IEEE boundaries in
`native/text/{text,json,uuid}.rs`, `concurrent/*`, `net` resolution, RNG
global state, `handles.rs` / `errors.rs`.

- **Where**: `crates/5-stdlib/axle_stdlib/native/` (`numeric/`, `sys/`, `system/log.rs`, `text/regex.rs`, `concurrent/`, `handles.rs`, `errors.rs`).
- **Docs**: `docs/internal/stdlib/` (pages per module).
- **What blocks**: nothing new; this section is a pointer to §3.3 and §3.7, which carry the state per module. The rest is declared permanently native (a design decision, not a task).
- **Guard**: `check_staticlib_set_is_complete.sh` as long as the archives remain.
- **Size**: n/a (pointer).
- **Depends on**: §3.3, §3.4, §3.7.
- > **To reconfirm:** the entry probably reduces to a pointer; the decision to make it deletable belongs to the final organisation of the ledger.

### 298. `@upsert`: five public roles for an idiom probe

An idiom optimisation (merging `getOrDefault` + `put` into a single table probe)
required the container to **declare five roles** in its surface
(`crates/5-stdlib/axle_stdlib/axle/collections/hashmap.axle`: `insert`, `lookup`,
`probe`, `slot_read`, `slot_write`), and the public contract carries **three claims “on the
author's word”** — “`probe` names the slot that `lookup` would have read”, “`lookup` /
`probe` mutate nothing observable”, “`slot_write` writes an occupied slot” — none of which anything checks.
The gain is performance, not ergonomics: `m.getOrDefault(k, 0)` +
`m.put(k, c + 1)` is written **exactly the same** with or without.

Three outcomes, in order of preference: recognise the idiom **by shape** (as
`realloc_idiom` folds `alloc; copy; free; publish` without annotation); reserve the
annotation for the stdlib, as `@wait` is (refused in a program by E0011); or keep it by
removing the three unverified claims from the public contract.

**Repro**:
`tests/samples/compile_pass/collections/upsert_fusion_answers_the_same.axle` — a
**user** class declares the five roles in it.

**Guard**: if recognition by shape is retained, a sample that merges the probe **without** the annotations and yields the same result.

**Where**: `crates/5-stdlib/axle_stdlib/axle/collections/hashmap.axle` (the five
`@upsert("insert" | "lookup" | "probe" | "slot_read" | "slot_write")`),
`crates/2-sema/axle_sema_passes/src/hir_passes/idioms/upsert_idiom/` (the consumer of the
annotation), `crates/2-sema/axle_sema_passes/src/hir_passes/idioms/` (the `realloc_idiom` model,
which recognises by shape).
**Docs**: `docs/internal/sema/` (the idioms page, `upsert_idiom`);
`docs/internal/language/` (surface annotations).
**What blocks**: a policy choice — recognise by shape (the model is shipped), reserve the
annotation for the stdlib as `@wait` is (E0011), or remove the three unverified claims from the public contract.
**Size**: M.
**Severity**: low (performance, not a defect; unverified public surface).
**Depends on**: §232 (annotation engine), §6.2 (sema → HIR).

---

### 299. Stdlib module naming: stutter and catch-all

Two surface defects of the same family, but with different mechanisms.

**The stutter.** The module is already in the path, and each name repeats it:
`json::jsonValidate`, `csv::csvField`, `uuid::uuidV4`, `version::versionCompare`,
`url::urlScheme`, `hashString` / `hashI64`. The `module::` already says where the name
comes from; repeating it **inside** the name adds nothing and lengthens every call.

**The catch-all.** `std::text` carries `regex`, `csv`, `json`, `encoding`, `escape`,
`uuid`, `url`, `version`, `hashing`, `checksum`, `boxing`, `text` — nine unrelated topics
under a word that means “character string”.

The two moves do not cost the same: renaming the **stem** changes the symbols, so it is a
**breaking** change to make in one batch with aliases; **moving** a module between groups
breaks **no** symbol (the mangling is keyed on the stem, not on the group) and can be done
in small pieces.

**Repro**: `git grep -n "fn jsonValidate\|fn csvField\|fn uuidV4"` under
`crates/5-stdlib/axle_stdlib/axle/`. Verified finding: `jsonValidate`, `csvField`,
`versionCompare`, `urlScheme`, `hashString`, `hashI64` are defined under `axle/text/`,
with the repeated prefix (`uuidV4` not re-verified).

**Guard**: for the move, an unchanged sample that compiles after a module is moved; for
the rename, the old stem and its alias coexisting in the same build.

**Where**: `crates/5-stdlib/axle_stdlib/axle/text/` (eleven files: `boxing`, `checksum`,
`csv`, `encoding`, `escape`, `hashing`, `json`, `regex`, `text`, `url`, `uuid`, `version`),
`crates/5-stdlib/axle_stdlib/build_modules/` (the stem and the module path),
`crates/5-stdlib/axle_stdlib/tests/common/mod.rs` (the tree walk).
**Docs**: `docs/internal/stdlib/text.md`; `docs/internal/stdlib/surface-convention.md`
(the method / free-function rule); `docs/internal/stdlib/tree.md`.
**What blocks**: the move breaks no symbol (mangling keyed on the stem); the rename of
the stem is a breaking change to ship with aliases. A naming decision to settle before any step.
**Size**: M (move); M (rename with aliases).
**Severity**: low (readability of the call).
**Depends on**: §11.2 (pending stdlib modules), §284 (prelude name shadowing).

---

### 300. `Thread` absent from the prelude

The prelude makes `Future` visible everywhere (a compiler type, minted by `spawn` and by
an `async fn`) but not `Thread`: the two halves of the same concurrency model therefore
follow two rules, and every file that joins a thread writes `use std::concurrent::Thread;`.

**Repro**: `crates/5-stdlib/axle_stdlib/axle/prelude.toml` — `Thread` must be imported;
`tests/programs/smalt` names it file by file.

**The counter-argument is already settled elsewhere**: `sqrt` / `round` / `pow` / `seed` /
`sin` stay out of the prelude **because a program is entitled to define them** — it does
not apply to `Thread`, whose name collides with no common name. The price of a prelude
name shadowed by a crate is known and tracked (§284): it is a cost, not a blocker.

**Guard**: a `compile_pass` that writes `Thread` without `use`, and the line added to
`prelude.toml`.

**Where**: `crates/5-stdlib/axle_stdlib/axle/prelude.toml` (table of auto-imported names;
`Future` appears there in a comment, `Thread` does not),
`crates/5-stdlib/axle_stdlib/axle/concurrent/concurrent.axle` (`class Thread`, line 59).
**Docs**: `docs/internal/stdlib/concurrent.md`; `docs/internal/concurrency/` (the `Thread`
and `Future` model).
**What blocks**: nothing technical; the choice is one of surface (one line of the prelude).
**Size**: S.
**Severity**: low (ergonomics).
**Depends on**: §284 (prelude name shadowing a crate).

---

### §583 — `Path` cannot list a folder 🟠

**Finding (ludax, 2026-11-12).** `std::io::path::Path` answers `exists`, `isFile`, `isDirectory`, `size`,
`mkdirs`, `delete`, but nothing gives the *contents* of a folder: neither `Path::list()`, nor an iterator, nor an equivalent
in `std::ffi::libc::fs`. A program that offers a choice of saves, levels or mods therefore cannot be written in portable Axle.

**Workaround in place.** smalt received a seam `platform::sys_dir` (one file per port) and a facade
`smalt::Folder` (`folders(path)`, `files(path)`, `readable(path)`):

- Windows: `FindFirstFileW` / `FindNextFileW` / `FindClose` on `path\*`, `WIN32_FIND_DATAW` read by offsets
  (attributes at 0, `cFileName` at 44, 592 bytes), names converted from UTF-16.
- Linux: `opendir` / `readdir` / `closedir`, `struct dirent` read by glibc x86_64 offsets (`d_type` at 18,
  `d_name` at 19), falling back to `Path::isDirectory` for `DT_UNKNOWN` and links.

**What the stdlib would need.** `Path::entries() : ArrayList<string> ! IOException` (names only, without `.` and `..`,
sorted so the result does not depend on the file system), or a closable iterator if allocation is to be avoided; and a way
to tell folder from file without a `stat` per entry (the system already gives it in the entry). The runtime shim `pathKind`
exists: a `pathList` of the same kind would suffice.

**Cost of the gap.** Two `unsafe`-adjacent files per port and two offset tables copied from the ABI, where a line of stdlib would suffice.

## Memory and ownership

The cases where the ownership or recycling of a field does not yet follow the flow.

### 5.10 Field reclaim still flow-insensitive 🟢

The owned-**local** reassignment reclaim is flow-sensitive (a per-slot
`Unique`/`Aliased` lattice on the kernel engine
`axle_sema_kernel::dataflow::solve_forward` over a HIR→CFG,
`drop_insertion::local_cfg` / `local_flow`). Two follow-ups remain:
- The **field** reclaim (`drop_insertion::field_plan`) is still
  flow-insensitive (whole-program disqualification). A flow-sensitive field
  version could ride the same `solve_forward` + a whole-program CFG.
- The ownership `flow` walker (`hir_checks/ownership/flow/walk/`) settles its
  loops through the kernel's `dataflow::loop_cycle`, but still hand-rolls its
  forward lattice and its branch `meet`. It is the natural second consumer of
  `solve_forward` — migrating it consolidates sema's dataflow on the one
  kernel engine.
- **Where**: `crates/2-sema/axle_sema_passes/src/hir_passes/memory/drop_insertion/fields/field_plan.rs` (module `field_plan`, declared in `mod.rs`), `crates/2-sema/axle_sema_passes/src/hir_passes/memory/drop_insertion/reclaim/local_reclaim.rs` (`eligible_reassigned_locals`) for the local side, `crates/2-sema/axle_sema_passes/src/hir_checks/ownership/flow/walk/`.
- **Docs**: `docs/internal/sema/transforms/drop-insertion.md` (“Local reclaim > The floor”).
- **What blocks**: the flow-sensitive rework of fields requires a whole-program CFG; the kernel `axle_sema_kernel::dataflow::solve_forward` already exists.
- **Guard**: a `compile_pass` of a `Shared` field reassignment followed by a conditional re-branch, with a count of releases.
- **Size**: M (field); M (migration of the `flow` walker).
- **Depends on**: none beyond `solve_forward`.

---

### 507. An aggregate has one owner: no implicit copy, `own` to transfer, `share` to share

Today `h.buf = mine;` **moves** a buffer or a class object (any later read of `mine` is `E0501`), `h.name = myString;` **co-owns**, `h.point = myPoint;` **copies**, and `let b = a;` on a struct that contains an array **shares the buffer** (`b.buf[0] = 7` writes into `a.buf`, verified). Three contracts for one line, decided by `Keep::of_stored_type` from the content of the type. The `E0501` diagnostic says “consumed by an `own` argument” although the program has no `own` argument.

**Decision**: the behaviour is read from the **kind** of the type, never from its content. Adding a field to a struct does not change what `let b = a;` means.

| Kind (read from the declaration) | `let b = a;`, `h.p = a;`, `return a;` |
|---|---|
| number, `bool`, `char`, enum without payload | copy |
| `string`, `Shared<T>` | co-ownership |
| struct, array, class object (and, for the same reason, enum with payload, tuple, `T[N]`) | **no implicit copy**: `own a` transfers, or it is rebuilt |

```axle
let b = a;                          // ✗ “a struct is not copied: `own a`, or construct it”
let b = own a;                      // ✓ transfer, `a` is dead (E0501 if read again)
let b = Vec3 { x: a.x, y: a.y, z: a.z };   // ✓ rebuilt
let b = a.plus(c);                  // ✓ fresh product: nothing to mark
let s = share a;                    // ✓ several owners: `a` is moved into a Shared
shift(a);                           // ✓ borrowed, never copied
```

The keyword is `own`, not a new `move`: `own place` is an **expression** that hands the ownership of the value to `place`, with the contract of an `own` parameter.

- **Written** where no declaration states the transfer and where a named source would stay
  readable: a store, a `let` or an element from a local, a non-`own` parameter or a field.
- **Not written** for the argument of an `own` parameter (the signature says it), for a fresh producer
  (`new`, call result), for an `own` parameter stored in a constructor, nor for
  `return`.
- `own` on a `string` or a `Shared` transfers without inc/dec; it is optional.
- `own` on a scalar or an enum without payload is an error: there is nothing to transfer.
- The explicit node becomes the **single source** of consumption, which removes the fragility of two drivers (`ctor_inline`).
- Reading a whole aggregate field into a `let` (`let p = h.pos;`) and copying an element (`a[i] = a[j]`) are refused for the same reason; one reads `h.pos.x`, lends `h.pos` to a function, or rebuilds.
- A borrowed parameter cannot be bound or stored (`E0513`, as for a class).

**What remains open**:
- Does the rule hold for **all** inline aggregates (struct, enum with payload, tuple, `T[N]`)?
  It is written that way; to be confirmed for the last three.
- `unshare` of a struct that owns a resource: `S | null` does not exist for it (`E0001`); its return form is to be decided.
- **An array copy primitive** is missing from the stdlib; rebuilding a struct that contains an array needs one.
- The number of corpus sites to migrate is not counted; the migration is mechanical (the compiler names each site).
- **The struct half is wired.** `let b = a;` on a struct that holds an array, an object or a `Shared<T>` is `E0794`; `copy a` and `own a` are the two moves (`docs/internal/memory/ownership/aggregates.md`). Remaining: the same rule for an array and a class object, `own` on a field, and `share` of a value.

**Repro**: `let a = S { buf: new i32[2], n: 1 }; var b = a; b.buf[0] = 7; return a.buf[0];` →
7; an `i32[]` stored in a field then read back → `E0501`; a `string` stored then read back → compiles.
A struct of scalars
or of `string` is not affected.

**Guard**: a `compile_fail` that fixes the message of the form without `own` (with the hint `own x`), for a struct, an array and an object; a `compile_pass` per form where `own` is written, optional or forbidden; a test that adds a field to a struct and checks that the verdict of a `let b = a` does not change.

**Where**: `crates/2-sema/axle_sema_facts/src/ownership/param/keep.rs` (`Keep::of_stored_type`, to be read on the kind), `crates/2-sema/axle_sema_passes/src/hir_checks/ownership/` (`apply_store_consume`), `crates/1-frontend/axle_parser/src/expressions/` (the `own` prefix), `docs/internal/memory/ownership/transitions.md`, `docs/public/language/tour.md` (“Structs — value semantics”).
**Size**: L. **Severity**: 🟠. **Depends on**: §484, §474, §515.

---

### 508. Three optimisations depend on the whole program, so they change without the line changing

- **Per-class atomicity**: the thread-locality analysis starts from the `spawn` / `Thread::run`
  and from the `extern` signatures; a `spawn` added elsewhere makes the refcounts of
  the whole class it reaches atomic. There is no way to write "this handle is local" with a
  check.
- **`Borrows` / `Consumes`**: a `Shared<T>` parameter is `Borrows` only if every observed call site
  passes a stable place; adding a call can change the emitted inc/dec.
  A parameter with no observed call site stays `Consumes`.
- **`refcount_pair_is_net_zero`**: the inc/dec pair of an alias disappears when it is read
  exactly once; one more read restores it.

None of these is a correctness fault: it is performance determinism — a benchmark
moves, and the regression cannot be bisected to the line.

**Decision**: split the `Shared` parameter convention into two **local** facts.

- Callee side, "does not retain" (this is already `captured_params`).
- Call-site side, "argument stable during the call": a local, a parameter or `self`
  through projections; a field read or a call result is not.
- `Borrows` then stops depending on the other call sites, and a read-only use of a
  stable place costs **no** refcount operation.
- For an unstable argument, it is the **caller** that holds a reference during the call.
- An alias that is only read while its source stays alive is a borrowed binding, whatever
  the number of reads.
- Atomicity stays per class, but each decision records its cause: the decision log
  names the cause (launch, `extern` signature, `Owner.field` edge), and the
  parameter convention as well as the alias pair record their refusals there.

**What remains open**: calls through a trait or a function value require a
single convention for all overloads (start with direct calls); the
methods and the constructors become eligible once the call-site fact is in place.

**Repro**: a local `Shared` without `spawn` → 0 `atomicrmw` in the IR; the same with a
`spawn` that touches it → 4 `atomicrmw` and 3 fences (`--emit=llvm`).

**Guard**: an IR test that fixes the number of refcount operations emitted for an alias, before
and after adding a read; a `compile_pass` `ALLOC_BALANCED` per argument form
(stable place, field, call result, fresh allocation).

**Where**: `crates/2-sema/axle_sema_passes/src/hir_analyses/memory/` (`thread_locality`),
`crates/2-sema/axle_sema_passes/src/hir_passes/memory/` (`param_rc_convention`, `refcount_balance`),
`docs/internal/memory/tiers/shared-refcount.md`.
**Size**: M. **Severity**: 🟡. **Depends on**: §487.

---

### 509. A getter that returns an owned field leaks the whole object, with no diagnostic

`fn data(self) : i32[] { return self.buf; }` is accepted. When the result leaves the scope that owns the object, the program is kept safe by **retaining the owner's destructor**, so the object leaks. This is the right side of caution, in an everyday idiom, and nothing signals it. The repository's doctrine ("an error, not a leak") leans toward refusing.

**Decision**:

- The getter stays **legal**: it is a **view** bound to the receiver.
- When the view outlives its owner (`return h.data();` from a function that owns
  `h`), it is an **error with a hint** — today the object leaks silently. No automatic copy
  is made.
- Taking a field out of an object is written `own self.field`, and the field must be `T | null`: the
  destructor is thus **forced by the type** to handle the null.
- A non-nullable field combined with a user `drop()` is refused: `E0788` already refuses the
  `own self` method that returns such a field.
- A class without a user `drop()` consumed by `own self` may return a field.

**What remains open**:

- A stdlib array-copy primitive is missing (the hint needs it).
- Check that the synthesised destructor is null-safe for a `T[] | null` field.
- The null-narrowing of a field is not tracked: `drop()` reads through a local.
- The refusal only covers the `own self` method that returns a field: the error on the view that
  outlives its owner (`return h.data();`) remains to be written.

**Repro**: `h.data()` returned from a function that owns `h` → compiles and runs.

**Guard**: a `compile_fail` on the refused form; an `ALLOC_BALANCED` on the form that
copies.

**Where**: `docs/internal/memory/philosophy.md` (the leak documented as design),
`crates/2-sema/axle_sema_passes/src/hir_checks/ownership/`.
**Size**: M. **Severity**: 🟠. **Depends on**: none.

---

### 510. Low-level control stops at `extern "C"`

Five gaps, each checked on the binary:

- **`@align(N)`** does not exist (`E0011`); allocations and arrays are aligned to 16
  at most, and a SIMD lane that asks for 32 is placed anyway.
- **`@layout(packed)` outside an `extern "<abi>"`** is refused (`E0751`): a binary buffer
  (file, protocol) goes through an `extern "C" struct`.
- **`sizeof<T>()` / `offsetof`** require a promised layout (`E0752`).
- **Bounds and overflow**: no unchecked, visible access (`xs[i]!` does not parse), no
  `checkedAdd` / `wrappingAdd` (`E0015`); integers always wrap.
- **No `asm!`, volatile or barrier** exposed.

The author set this batch **out of scope** of the November surface wave; it remains to
decide whether Axle wants to write its own runtime (in which case `asm!` and volatile are needed), and the
gate of an unchecked access must be as visible as `unsafe`.

**Repro**: `@align(32) struct V { x : i32; }` → `E0011`; `n.checkedAdd(1)` → `E0015`.

**Guard**: one `compile_pass` per retained form.

**Where**: `crates/2-sema/axle_sema/src/` (layout annotations), `docs/internal/memory/tiers/overview.md`.
**Size**: S to L depending on the gap. **Severity**: 🟡.

---

### 511. Concurrency exposes two entry points for a thread, and a `join` that throws on the happy path

- `Thread::run(f)` starts a thread; `Thread::create(f)` then `t.run()` also: two
  ways, of which the instance `run` is confused with the static `run`.
- `Thread::run` and `t.join()` declare `! IllegalStateException`: the happy path of a
  valid handle forces the caller to declare the exception (`E0005` otherwise).
- `t.timeout(ms)` waits and returns the value; `await t.timeout(ms)` is `E0728`, and the name
  suggests an awaitable handle.
- No type **owns** the data a lock protects: `synchronized (x)` locks an object identity,
  and a `Shared` mutated without a lock compiles.

The author set these points out of scope of the November surface wave; they remain to
be decided one by one.

**Repro**: `let t : Thread = Thread::create(w); t.run(); t.join();` in a `main` without `!` → `E0005`.

**Guard**: one `compile_pass` per retained form, one `compile_fail` per refused form.

**Where**: `crates/5-stdlib/axle_stdlib/axle/concurrent/`.
**Size**: S to M. **Severity**: 🟢. **Depends on**: §300.

---

### 512. The same intent has several call forms in the stdlib

| Intent | Forms today |
|---|---|
| write | `print` / `println`, `Console::print` / `println`, `PrintWriter.print` |
| length | `s.length` (property), `xs.size()` (method) |
| default value of a read | `m.get(k) ?? 0` and `m.getOrDefault(k, 0)` |
| result of a mutation | `add` → `bool` (always true), `set` → `bool`, `put` → `void`, `pop` → nullable, `removeAt` → exception |
| text | `@derive(ToString)` + `.toString()`, `${x}`, `println(x)` |
| iterate a `string` | impossible (`E0517`); `char` UTF‑32, `string` UTF‑8, `length` in code points |

The missing rule can be stated: a name that reads stored state is a property, a name that
computes or can fail is a method, a name without receiver is a free function of the
module. The four channels of one same out-of-bounds case are already tracked by `§472` (I-17).

**Repro**: `xs.add(1)` returns a `bool` that nobody can test to be false; `let n = s.length;`
`let m = xs.size();` in the same program.

**Guard**: a stdlib test that refuses an error condition crossing two channels.

**Where**: `crates/5-stdlib/axle_stdlib/axle/`, `docs/internal/stdlib/surface-convention.md`,
`docs/public/language/conventions.md`.
**Size**: M (breaking on the stdlib). **Severity**: 🟢. **Depends on**: §472.

---

### 513. `type X = Y` creates a distinct type, not an alias

`type UserId = i64; let u : UserId = 4;` is `E0001` (the literal is `i32`, `UserId` is its own
`TypeId`, wrapping a field); `let n : i64 = u;` too. The keyword and the docs say "alias";
the compiler builds a nominal type.

**Proposal**: name the two notions — `type X = Y` as a transparent alias without `TypeId`, and
a distinct word for the nominal type (`newtype`).

**Repro**: the two lines above → `E0001`.

**Guard**: a `compile_pass` for the transparent alias, one for the nominal type.

**Where**: `crates/2-sema/axle_sema_lowering/src/hir_builder/type_def/`, `docs/internal/language/types.md`.
**Size**: S. **Severity**: 🟡 (breaking).

---

### 582. `==` compares content: exact mixed numbers, tuples and `T[N]` remain 🟡

Language decision: `==` is **content** equality, `===` is **identity**. Delivered: `===` /
`!==` (identity, E0772 on a value), `@derive(Eq, Hashable)` on struct and enum, `==` on a
struct / data-carrying enum / class through its `equals` (E0761 without `equals`, hint `@derive(Eq)` /
`===`).

**What remains.**

- **Exact mixed numbers**: `i32 == u32` (refused today, E0001), exact `i64 == f64`
  (`9007199254740993 == 9007199254740992.0` is true: the integer is rounded to `f64`), a negative signed value never equal to an unsigned one, `NaN` equal to nothing. Requires a mark of the equality form
  on `HirCmpBinary` (serialised field: bump of `CURRENT_SCHEMA_VERSION`) and a gate in
  `axle_codegen_llvm_kernel` (range test + conversion round trip).
- **Tuples and `T[N]` of Eq elements**: refused (E0761); they have no `equals` method to call,
  element-by-element equality remains to be written.
- **`T | null`**: `==` between two `T | null` compares the address as long as `T` is a class, and
  refuses a struct; comparing payloads when both are present remains to be done.
- **Identity mark**: `===` marks its node with a common type `Ptr(None)`, for lack of a
  dedicated field; a `User(id)` not yet registered is not refused by `===`.

**Where**: `crates/2-sema/axle_sema_lowering/src/hir_builder/expr/binary/` (`cmp.rs`, `structural.rs`),
`crates/2-sema/axle_sema_passes/src/hir_checks/types/aggregate_equality.rs`,
`crates/3-codegen/axle_codegen_lowering/src/ops/cmp.rs`.

**Guard**: a `compile_pass` per case with a distinct exit code, a `compile_fail` per refusal.

**Size**: M.

### §611 — `copy` duplicates neither a function value, nor a `Weak<T>`, nor a nullable struct 🟢

`copy a` copies field by field (`value_gestures::copy_shape`): the bytes for a plain datum,
a clone for a `string`, a fresh buffer for a `T[]` of numbers, of `Shared<T>` or of `string`,
the handle for a `Shared<T>`, the `clone()` of its class for an object, an element-by-element walk
for an array of structs or objects, and a nullity test for a `T | null` over a
string, an array or an object. Any other field is refused (`E0796`), and the struct can then only be passed by `own`.

```axle
struct Watch { pub target : Weak<Node>; pub n : i32; }
let g = copy h;      // E0796: `target` is a `Weak<Node>`, which has no copy
```

**What blocks.**

- A function value: its captured environment has an owner that the copy cannot reproduce
  without deciding who frees it.
- A `Weak<T>`: the copy would have to take a weak count, and the HIR has no `WeakInc`.
- A nullable struct (`S | null` where `S` holds storage): its tagged form has no teardown,
  so neither the copy nor the original would free what the value holds.
- An array of arrays: the element-by-element walk does not apply to an element that is itself
  a walk.
- A `string[]` is copied into a fresh buffer that names the same strings, because a `string[]` does
  not own its strings. The day its slots own them (§539), this form must clone.

**Guard**: `compile_fail/structs/copy_of_a_struct_holding_an_object.axle` holds the refusal of a
class without `clone()`; a balanced `compile_pass` per lifted form.

**Where**: `crates/2-sema/axle_sema_lowering/src/hir_builder/expr/mem/value_gestures/copy_shape.rs`.
**Docs**: `docs/internal/sema/lowering/value-gestures.md`. **Size**: S per form.
**Depends on**: §539.

## Project, CLI, modules and entry point

The project tooling that touches the language: workspaces, module discovery, annotations, program entry, CLI spelling.

### §127 — The program entry: the design is settled, nothing is built 🟠

**What S5 deferred, and what remains whole.** The stackful-task plan makes
`spawn` a stack and not a `pthread_create` (S2, delivered); it lacks the
piece that only makes sense at the first second OS thread, and this entry is
its own:

- **`axle_runtime_main`** — "the entry becomes a task on the program's thread".
  Today `main` runs as `main`: it is the program's thread,
  and it *is* the carrier because a non-task frame runs in place
  (`concurrency/blocker/handoff.rs`, `may_run_in_place`).

**The design has been arbitrated, and the arbitration is the useful content of this
entry.** Two forms were in contention: **A**, the runtime defines the entry and
calls the program; **B**, no new symbol — carriers created lazily, the program thread remaining carrier 0. **A holds, and B is
more costly than it looks.** The decisive reason is not size,
it is that **B reintroduces an entry symbol anyway**: the ABI of a
task is `extern "C" fn(*mut u8) -> i64` while `main` is `i32(void)`;
putting `main` on a carrier therefore requires that entry under a second addressable symbol — exactly the renaming that A already pays for.

**To reopen before building A**: the delivered carrier pool is form
**B** without its cost — `carrier_registry::boot` starts the carriers
lazily at the first `spawn`, the thread that boots becomes carrier 0, and
`main` remains a non-task frame that drives the loop in place
(`concurrency/carrier/mod.rs`, "which is what leaves `main` a carrier without
the runtime taking the entry point over"). The argument of the arbitration that
cited an invariant of `blocker/mod.rs` ("a task stays on the carrier that
minted it") no longer holds: a task migrates once, before it has run,
to a peer. What A would still bring — `main` parkable like a task —
must be justified by a measured need, failing which the entry is removed.

**The renaming is not eight mechanical edits, and that is what misleads.** `fn_name::MAIN` carries **two roles run together**, and the change separates them:

| Role | Site | What it becomes |
|---|---|---|
| The **emitted symbol name** | `axle_codegen_lowering/src/functions/declare.rs:86` — `let llvm_name = f.linked_symbol();` | `axle_runtime_main`, through the `link_name` mechanism **that already exists** (read via `linked_symbol()`) |
| The **identity** "this is the program entry" | `HirFunction::is_program_entry()`, read by `emit_body.rs:134,161`, `return_policy.rs:26,64`, `declare.rs:65` | unchanged: it tests `f.name`, which the renaming does not touch |

This is what makes A affordable: `declare.rs:86` already falls back on `f.name`, so
putting a `link_name` on the entry function renames the symbol **without
a single reader of `is_program_entry()` moving**. The eight sites that read the literal `"main"` elsewhere (`profile_map.rs`, `profile_dump.rs`,
`commands/profile.rs`, `axle_cli/tests/integration/emit.rs`, …) follow what they look for — the symbol, or the identity — and none decides the layout.

**The painful site, and it is the one that sets the price.** `post_link.rs:57`
(`if f.name() == fn_name::MAIN { continue; }`) keeps `main` `External` **by
name**, while `link_visible_symbols` (`post_link.rs:192`) admits only the
`c_export`s, the definitions owned by the unit and the shared state.
The entry symbol is none of the three: internalised, it is removed by
`globaldce`, and `libaxle_runtime.a` — **another translation unit**, the
Rust layer is not folded into bitcode (`axle_runtime/README.md:8`) — finds nothing left against which to resolve its call. A fourth
category is therefore needed in `link_visible_symbols`, and the comment at `post_link.rs:54`
is rewritten in the same commit (CONV-035: a comment that contradicts the code
is a bug in one of the two).

**Reservation to lift before writing the first line**: `libaxle_runtime.a` is
linked into every binary, but the binary of a **C consumer** of the stdlib
(the `c_export` case) expects a platform `main`. An entry defined by the
runtime must therefore stay compatible with this path, or the path must be
declared out of scope in the same commit.

**Planned exit**: S8 does not remove it — it survives the death of `async fn`.
This entry is **removed** when `axle_runtime_main` is put in place, not before.

**Where**: `crates/3-codegen/axle_codegen_lowering/src/functions/declare.rs`
(`f.linked_symbol()`), `crates/3-codegen/axle_codegen/src/post_link.rs`
(`internalize_post_link`, `link_visible_symbols`),
`crates/0-base/axle_hir/src/program/model/functions/function.rs` (`is_program_entry`),
`crates/0-base/axle_common/src/abi/fn_name.rs` (`MAIN`),
`crates/4-runtime/axle_runtime/src/concurrency/carrier/registry.rs` (boot),
`crates/4-runtime/axle_runtime/src/concurrency/carrier/drive.rs` (the phrase
"leaves `main` a carrier"), `crates/4-runtime/axle_runtime/src/concurrency/blocker/handoff.rs`
(`may_run_in_place`).
**Docs**: `docs/internal/runtime/modules/concurrency/carrier-registry.md` (section *Boot*).
**Repro**: none — design, no behaviour to reproduce. `axle_runtime_main`
does not exist in any file of the repository (verified).
**What blocks**: two open decisions — (1) prove that a parkable `main`
is needed (otherwise the delivered form B suffices and the entry is removed); (2)
compatibility with the C consumer of the stdlib (`c_export`), which expects a
platform `main`.
**Guard**: none. The guard will be an integration test that runs a program whose `main` is parked ("parkable `main`"); to be written with the construction.
**Size**: M.
**Severity**: low (no observable defect today; design debt).
**Depends on**: §5.9 (async), §15.4 (reactor).

### 254. No automatic module discovery 🟢

A crate must **list each of its modules** for them to be compiled. The
real corpus does it by hand, and forgetting a line is a silent error:
the file exists, is not compiled, and nothing says so. No page promises
the opposite, but nothing warns either.

**To close it**: every `.axle` under `src/` — and under the directories of the active port — is part of the crate; the root file declares only the
re-exports. The port system already knows **which** root is active
(`axle.toml`), so the rest is a directory enumeration.

**Guard**: a three-module project whose root file names none of them
compiles and reaches the third; plus the refused case (two files in the same
directory declaring the same module name).

**Where**: `crates/6-tools/axle_project/src/graph.rs` (the import graph, which follows
the `use`s), `crates/6-tools/axle_project/src/use_paths.rs`,
`crates/6-tools/axle_project/src/model.rs` (`file_set`, `discover`),
`crates/6-tools/axle_project/src/manifest.rs`.
**Docs**: `docs/internal/lsp/project-model.md` (*Discovery at a glance*, the `use` → file graph).
**Repro**: a `src/` folder with three `.axle` files whose root imports only one
module: the CLI compiles only the module reached by `use`; the other two
are not compiled.
> **To reconfirm:** the current mechanism is a walk from the entry through `use` (no `mod` keyword, no list in `axle.toml` read back). The statement
> "a crate must list each of its modules" therefore has to be reworded before sizing the entry: the real problem is the **silent non-compilation**
> of a file not imported, not a list to maintain by hand.
**What blocks**: a surface decision — must every `.axle` under
`src/` belong to the crate (and so be compiled and checked), or does the `use` graph remain the only route. The active port is already known (`axle.toml`).
**Size**: M.
**Severity**: low (an unimported file is not compiled; the signal is missing).
**Depends on**: §19 (multi-crate), §79 (directory and port visibility).

### §861 — Two modules of one crate cannot declare the same type name 🟢

The top-level names of a crate form a single namespace, whatever the module: the path
`crate::a::shape` separates nothing.

```
src/a/shape.axle   pub trait Shape { fn v(self) : i32; }
src/b/shape.axle   pub trait Shape { fn v(self) : i32; }
src/main.axle      use crate::a::shape::…;  use crate::b::shape::…;
```

**Repro**: `axle build` on this project → `E0003 Duplicate declaration: Shape` on `src/b/shape.axle:1`.
Across two **crates**, the same name is accepted and the two traits stay distinct (an object of the
`Shape` of one is refused where the other's is expected).

**What to decide**: a namespace per module (the `use` path already qualifies the symbol), or a namespace per crate, accepted — and in that case written in `docs/public/language/` and in the E0003 message, which does not say that the other declaration lives in another module.
**Where**: `crates/2-sema/axle_sema_lowering/src/hir_builder/tables/names.rs` (`types_by_name` per crate,
`lookup_type`), `crates/2-sema/axle_sema_core/src/error/msg/name.rs` (`duplicate_declaration`).
**Docs**: `docs/public/getting-started/projects.md`.
**Guard**: a multi-module `compile_pass` with two same-named types if the namespace becomes per module; a
`compile_fail` E0003 naming the two modules otherwise.
**Size**: M (per module) / S (accepted).
**Severity**: 🟢.
**Depends on**: §254 (module discovery).

### 19. Multi-crate / workspaces — follow-ups

Open follow-ups (none blocking):
- **LSP cross-crate** (Phase 6, deferred): the LSP per-file model
  (`axle_project::unit` / `model::build_unit`) still folds cross-crate
  `use` in with `keep_cross_crate=false` (blanked), so hover/completion
  resolve **within** a crate but not across the boundary. Needs the
  workspace graph + `ExportTable` threaded into the span-preserving unit
  builder. No regression today — cross-crate editor resolution simply
  isn't offered yet.
- **Qualified cross-crate *type* without `use`** (`dep::Type` in type
  position): only the `use dep::Type;` form resolves cross-crate types.
  The gap starts at the parser, not at sema — type position accepts a bare
  identifier and `AxleType::Named` carries a single `name: String` with no path
  segments (`axle_parser/src/types.rs`), so `resolve_named`
  (`hir_builder/types/resolve_ctx.rs`) is never handed a path to resolve.
  Wiring it means a path-shaped type in the AST first, then
  `ctx.resolve_crate_item` when the root is a dep alias.
- **Unknown crate alias — no dedicated diagnostic**: a `use foo::x` whose
  root is unknown falls back on the opaque import path, and a qualified `foo::x()` on callee-not-callable. The code `E0026` has since been taken over by trait conformance (`class_missing_trait_method`), so reintroducing this diagnostic requires a new code.
- **Stdlib `use` aliases are workspace-global** in a multi-crate build
  (the `base` view is shared): `use std::io::println as p` in crate A
  makes `p` visible in crate B too. Benign (same stdlib everywhere); make
  per-crate if it ever bites.
- **git / registry dependencies**: `Dependency` is path-only; the enum is
  shaped for future `git`/registry sources + SemVer resolution.

> Ownership note: the resolution gaps — qualified cross-crate type without
> `use`, unknown crate alias, stdlib `use` aliases global to the workspace — are **sema** work (`axle_sema::types::resolve_named` / the `base`/`local` split of the `IdTable`), not `axle_project`. The only item on the `axle_project` side is the heavy one: the `git`/registry sources of `Dependency` (a fetcher + a SemVer resolver, not a bounded patch).

- **Where**: `crates/6-tools/axle_project/src/manifest.rs` (`enum Dependency`, path only); `crates/2-sema/axle_sema_lowering/src/hir_builder/pre_passes/xcrate.rs` (`register_xcrate_use`); `crates/2-sema/axle_sema_lowering/src/hir_builder/ctx/crate_ctx.rs` (dependency alias); `crates/6-tools/axle_project/` for the LSP model (`unit` / `model::build_unit`).
- **Docs**: `docs/public/toolchain/manifest.md` (`[dependencies]`), `docs/internal/lsp/` (multi-file project), `docs/internal/overview/`.
- **What blocks**: (1) cross-crate LSP: `keep_cross_crate=false` in `build_unit`; the workspace graph and `ExportTable` are needed; (2) qualified type `dep::Type`: `AxleType::Named` carries only a `name: String` (`axle_parser/src/types.rs`), so `resolve_named` never receives a path; (3) unknown crate alias: no dedicated diagnostic, a code to mint (`E0026` taken over); (4) `use std::…` aliases global to the workspace; (5) git/registry sources: fetcher + SemVer resolver.
- **Guard**: (1) LSP hover/completion test crossing a crate boundary; (2) `compile_pass` of a `dep::Type` in type position; (3) `compile_fail` on `use foo::x;` with `foo` unknown; (4) two-crate fixture with different aliases.
- **Size**: (1) M; (2) M; (3) S; (4) S; (5) L.
- **Depends on**: (2) depends on a type path in the AST; (5) is not bounded.
- > **To reconfirm:** the entry "qualified type without `use`" is described as open; the current state of `AxleType` has not been re-read. Points (2)-(4) belong to sema (see the ownership note above), (1) and (5) to `axle_project`.

---

### 24 No CLI spelling to switch off a feature

`axle build --features <names>` turns on a feature of the root crate, and a
`[dependencies]` edge requests one from its dependency — two sets that
merge when two dependents diverge
([`workspace::builder`](../../crates/6-tools/axle_project/src/workspace/builder.rs),
guards `test_root_features_flag_does_not_reach_a_dependency`, `test_dependency_edge_enables_a_feature_and_two_edges_union`).

The mechanism already knows how to switch off: `fold_features(declared, requested)`
reads `requested` before the declared default, so a requested `false` wins.
Nothing on the CLI side can write it — no `--no-default-features`, no
removal syntax in `--features`. A feature declared `true` by default can therefore only be switched off by editing the manifest.

This is narrow as long as no feature of the corpus starts on; it
stops being so at the first backend a library wants to enable by
default.

- **Where**: `crates/6-tools/axle_project/src/ports/table.rs` (`fold_features`, reads `requested` before the declared default); `crates/6-tools/axle_project/src/workspace/builder.rs` (guards `test_root_features_flag_does_not_reach_a_dependency`, `test_dependency_edge_enables_a_feature_and_two_edges_union`); `crates/6-tools/axle_cli/` (no `--no-default-features` nor removal syntax found by search).
- **Docs**: `docs/public/getting-started/projects.md` ("Features"), `docs/internal/overview/` (ports), `docs/public/toolchain/manifest.md`.
- **What blocks**: the CLI cannot write a requested `false`; `fold_features` already can.
- **Guard**: a CLI test `--no-default-features` (or `--features -name`) that switches off a feature `true` by default; extend `test_root_features_flag_does_not_reach_a_dependency`.
- **Size**: S.
- **Depends on**: none.
- > **To reconfirm:** the choice of syntax (`--no-default-features` or removal by `-name`) is a decision to make before the code.

---

### 232. Unified annotation engine (`axle_attr`) — design not built, never taken up

Three disjoint mechanisms carry the same concept — *a named fact attached
to a declaration*: (A) the surface annotations (`@derive` desugared from a
table, `@link_name` recognised by string comparison, `@vectorize` / `@unroll`
carried by an enum copied layer by layer); (B) the compiler facts (~40 fields on `HirFunction`, wired by hand); (C) field / class annotations — non-existent. No column shares a line of code with the
others: neither a common type "resolved annotation", nor a registry that knows where a name
applies, which arguments it accepts, who handles it.

A first foundation has been laid under a **different form** from the plan
(`axle_sema_kernel::annotation` + the table of the seven annotations in sema), which closes three of its findings; but nothing is carried on the HIR (`AttrSet`),
`@vectorize` / `@unroll` remain outside the engine, and `@target` / `@upsert` /
`@derive` are in the `Free` form there.

**What unblocks it is a language decision, not consolidation**:
reflection (`std::reflect`), ORM (`@Entity`), an annotated field surface. The
four existing annotations work today — badly, but they work — so nothing requires an engine except what it opens. The prerequisite already laid is the
analysis scheduling table (`hir_analyses/schedule.rs`): the plan must
**not** re-propose a scheduler, it must hook into what exists
(`verdict` / `Stamped`, codegen's `read/` gate). Resuming = first deciding the user-facing surface.

**Where**: `crates/2-sema/axle_sema_kernel/src/annotation/` (the foundation laid),
`crates/2-sema/axle_sema_lowering/src/hir_builder/annotation/mod.rs` (the Axle policy
on this engine), `crates/0-base/axle_ast/src/declaration/mod.rs` (`LINK_SYMBOL`,
`TARGET`, `UPSERT`, `DERIVE`…), `crates/2-sema/axle_sema_passes/src/hir_analyses/schedule.rs`
(the scheduler to reuse), `crates/3-codegen/axle_codegen_lowering/src/optimization/attrs/runtime_attrs/catalogue.rs`
(`RuntimeAttrSet`, codegen side only).
**Docs**: `docs/internal/overview/kernels/annotations.md` (the kernel foundation);
`.claude/audit/proposals/annotations/README.md` (design, dated, non-normative).
**Repro**: none (design). Verified finding: no `AttrSet` nor `AttrRegistry`
on the HIR; the only `AttrSet` is `RuntimeAttrSet`, on the codegen side.
**What blocks**: a language decision on the annotation surface (reflection,
ORM, field annotation), not a consolidation workstream.
**Guard**: none; when a real consumption arrives, one sample per
migrated annotation.
**Size**: L.
**Severity**: low (design debt; the four annotations work).
**Depends on**: §292–§302 (surface ergonomics), §15.5 (syntax coherence).

### §1076 — No shared-library output: an Axle library cannot be loaded by a host that loads DLLs 🟡

Exporting is done (`extern "C"` with a body, `--emit=object`, `--emit=header`: `docs/public/interop/exporting.md`), but the only artefacts are an executable and a relocatable object. There is no `--emit=shared` / `kind = "cdylib"`, so a program that wants to *load* Axle code instead of linking it has nothing to load. The case that surfaced it: `smalt` (a window, 2-D and software-3-D library written in Axle) wants a Node.js package, and the natural shape is a native addon (`.node` is a DLL exporting `napi_register_module_v1`, importing `napi_*` from `node.exe`). Without a shared output the package has to ship a separate executable and talk to it over stdin/stdout (`smalt/nodejs/host`), which costs a process, a copy of every pixel buffer and the loss of in-process calls. The same gap blocks `ctypes` / `dlopen` consumers and plugin hosts.

What a shared output needs, none of it verified:
- **The link step**: `.dll` on Windows (an import library beside it), `.so` on Linux, from the object plus the four runtime archives (`axle_stdlib`, `axle_runtime`, `axle_tls`, `axle_reactor`), with the exported symbols and nothing else visible.
- **Runtime initialisation**: the runtime assumes it owns the process (allocator, refcounting, exception state, task scheduler, `axle_simd_init`). Loaded into somebody else's process it needs an explicit init/teardown pair the host calls (or runs from `DllMain` / a constructor), and a statement of what is thread-safe when the host calls in from several threads.
- **Unload**: what happens to tasks and timers still running when the library is unloaded.
- **Imports resolved against the host**: an `extern "C" from "node"` block names a module with no import library on Windows (the symbols live in `node.exe`); either a delay-load/`GetProcAddress` idiom (the one smalt's Vulkan loader already uses) or an `@link` form that leaves a symbol unresolved until load.

**Repro**: `axle build lib.axle --emit=shared` is not a spelling; `--emit=object` then a hand-written `link /DLL` has not been tried against the runtime archives.
**Guard**: to write — a sample that builds a library exporting one function, loads it from a C program with `dlopen` / `LoadLibrary`, calls it twice from two threads, unloads it, and exits clean; plus a leak check on the runtime state.
**Where**: `crates/6-tools/axle_cli/src/` (the `--emit` selector and the link step), `docs/public/interop/exporting.md` ("Linking it").
**Docs**: `docs/public/interop/exporting.md`.
**What blocks**: the runtime-initialisation contract above, not the linker command.
**Size**: M (link step), L (runtime init and unload).
**Source**: smalt Node.js package, 2026-12-06.

---

## SIMD

The vector suites: builtins, validator, dispatch.

### 8. SIMD — follow-ups

Open follow-ups:

- **Runtime kernels beyond floats** — the dispatch-table kernels
  (FMA + `sum`/`max`/`min`) cover `f32x4/f32x8/f64x2/f64x4`; integer
  reductions lower through LLVM intrinsics directly (fine), but a V4
  (AVX-512) kernel tier is unexercised in CI.
- **A no-alias set by the author on a *loop*** — `@vectorize` /
  `@unroll` ship, and `@noalias` exists on a **parameter**
  (`axle_parser::declarations::functions::match_param_noalias_annotation` →
  `FunctionDecl.noalias`). What is not parsed is a loop-level hint feeding
  `!alias.scope` metadata. Ties into §6.3 A-2.
- **`auto_vectorize` coverage growth** — the pass is gated to affine
  same-index element-wise loops; its list of uncovered cases lives in
  [`simd/auto-vectorize.md`](../../docs/internal/simd/auto-vectorize.md).
- **The `VectorOp` surface remains to be completed first.** The lane conversions,
  the two-source shuffle, `laneMin` / `laneMax` / `abs` / saturating /
  `mulHigh` / `dotPairs` / `leadingZeros` / `popcount` and `storeCompressed`
  are in place for integer lanes; still missing:
  - the **per-lane floating negation and absolute value** (the doc of
    `emit::build_vec` in `auto_vectorize` notes that the HIR carries no floating vector unary
    operator, which leaves scalar the loops that contain one);
  - **`laneMin` / `laneMax` on floating lanes** (`llvm.minnum` / `maxnum`,
    with the NaN rule to choose);
  - the **integer ↔ float conversion** per lane (`convert` refuses a floating lane,
    E0718).
- **Writing words into a `u8[]`** — to note in the catalogue of `optimisations.md`
  §1.13: nothing writes a 32-bit word into a `u8[]` nor reads it back as
  one byte (`bswap` / `movbe` absent from every binary of the corpus), so the byte order
  is recomposed byte by byte.

- **Where**: `crates/3-codegen/axle_codegen_lowering/src/vector_builtins/mod.rs` (`lower`, `LaneMin` / `LaneMax` → `lanewise::lower_intrinsic`), `crates/0-base/axle_common/src/vectorize.rs` (`VectorizeHint`), `crates/3-codegen/axle_codegen_lowering/src/loops/metadata.rs` (`attach_loop_metadata`, cited by `vectorize.rs`).
- **Docs**: `docs/internal/simd/builtins/lanewise.md` ("Common rules": `laneMin` / `laneMax` refuse a floating lane, E0718), `docs/internal/simd/builtins/convert.md`, `docs/internal/simd/auto-vectorize.md`.
- **What blocks**: (1) floating `laneMin`/`laneMax`: choice of the NaN rule (`llvm.minnum`/`maxnum`) to decide; (2) floating negation and absolute value: no floating vector unary in the HIR; (3) integer ↔ float conversion per lane: `convert` refuses a floating lane (E0718).
- **Guard**: one `compile_pass` per operation with output checked on a NaN lane; a `compile_fail` for the operation not yet supported.
- **Size**: M (floating `laneMin`/`laneMax`); M (conversion); S (negation).
- **Depends on**: (1) NaN decision; (3) §8 for floating `convert`.
- **Loop alias**: no `alias.scope` is found; `VectorizeHint` carries only a `@vectorize` / `@unroll`. The `@noalias` stays on parameters (`FunctionDecl.noalias`). Link to `§6.3 A-2`.
- **Word writes into `u8[]`**: to record in the catalogue `optimisations.md` §1.13; no fix here.
- > **To reconfirm:** the entry "floating negation and absolute value" has not been searched for separately.

---

---

### 548. No floating ↔ integer scalar reinterpretation (`f32` ↔ `u32`)

**The fact.** Nothing reads the bits of an `f32` as a `u32` nor the reverse. Vectors have it
(`u32x4.reinterpret(f32x4)`), scalars do not. Found in Ludax in three places:
`src/data/model/ieee.axle` rebuilds a binary float "by hand" (sign, exponent,
mantissa), the display's sRGB table was first indexed by a square root (three `sqrt`
per pixel) then by two linear segments, for lack of the ability to index it by the exponent and the high bits
of the mantissa, and a float hash goes through a conversion.

**What is needed.** `x.bits() : u32` / `f32.fromBits(u)` (and the `f64` / `u64` twins), lowered to
`bitcast`. No semantics to invent: no trap, no canonical NaN.

**A third program asks for it (`cubecore`, 2026-12-22).** Both directions, `f32` and `f64`: the binary world format and the network protocol carry floats as big-endian bits, a float hash must equal Java's `floatToIntBits`, and a parity test against a reference compares bits, since `==` hides the sign of zero and refuses a NaN. `§1066` asks for the same builtin from the stdlib side: one change closes the float half of both.

**Workaround.** `u32x4.reinterpret(f32x4.splat(x))[0]`, not measured.

**Guard.** A `compile_pass`: `f32.fromBits(x.bits()) == x` for values including a NaN with payload and `-0.0`; an IR test: a single `bitcast`.

**Measurement (blockland, 2026-11-12).** A fourth place, on the per-pixel path of the game
`games/blockland`: `lightExp2` (`ludax/src/render/light/light_math.axle`), called one to three times
per haze pixel. For lack of being able to write a float's exponent, `lmathPow2Int` builds
`2^n` through eleven squaring steps; in the `-O 3` IR (`axle 0.20.0-dev 9dff274`) this makes
20 `select` and eleven `fmul double` after a series of which ten `fdiv double` remain (119 lines for
the function). `lmathLog2D` normalises its mantissa by a loop of halves, for the same reason.
With `f64.fromBits`, `2^n` is a shift and a `bitcast`.

**Size**: S.

### 549. Manual SIMD: floating lanes have neither square root nor indexed read

**The fact.** Beyond what the "The `VectorOp` surface" list above already notes (floating `laneMin` /
`laneMax`, integer ↔ float conversion, negation), an image kernel written in `f32x8`
runs into two absences: `sqrt` per lane (`llvm.sqrt.v8f32`) and the read of a table by a
vector of indices (gather; `optimisations.md` cites it for the auto-vectoriser, not for the
manual surface). Ludax's display loop (sharpening, bloom, tone curve by table,
sRGB code by table, dithering) therefore cannot be written in manual SIMD, and the auto-vectoriser
does not take it (§640).

**Bench.** `tests/bench/game_numerics/display_compose` and `tonemap_srgb`.

**Size**: S (`sqrt`), M (gather, with its bounds precondition on the index vector).

**Depends on.** The per-lane float → integer conversion of the list above (a table index
comes out of a float).

### §872 — Safe numerics: finish the batch, `+ - *` stays wrapping 🟡

**Decision.** `+ - *`, `-x`, `+= -= *=`, `++ --` **wrap** (modulo 2^bits), as before. Exact overflow (trap) is shelved: a single switch,
`ArithOverflow::PLAIN_OPERATOR` (`PlainOverflow::Wraps` | `Traps`), read by
`OverflowSafety::can_trap` / `permits_modular_rewrite` and by the table `ops/overflow.rs`. The full
state of exact overflow is on the branch `shelf/exact-overflow`.

The language has no wrapping operator (`+%` and its variants): the plain operator wraps,
like `+` in Rust's release mode, and the intent methods (`wrappingAdd`, `saturatingAdd`, `checkedAdd`, …)
remain to say another meaning.

**Why.** The trap is in the loop body: LLVM no longer vectorises a reduction, and
no interval proof saves a sum over data. Measured at `-O3`, best of 3:

| Case | Exact | Wrapping | Gap |
|---|---|---|---|
| sum of `i32` over 4M elements | 194 ms | 76 ms | ×2.5 |
| sum of `i64` of `i32` elements | 194 ms | 124 ms | +56 % |
| Collatz (`3*n+1`, `+1`) | 521 ms | 431 ms | +21 % |
| 2D stencil (`y*w + x`) | 202 ms | 202 ms | 0 |

The `c++` counters (`for`, `while (i < n)`) and a guarded `-x` drop back to zero checks; the cost
is concentrated in reductions and products over unknown values.

**To reopen: the deferred check of a reduction** (`s = s + e`, `s` read nowhere else in the body, body with no other effect): accumulate without checks and verify once after the loop, which
makes the loop vectorisable.
- Addends of known sign (counts, bytes, `& 7`, unsigned): the sum is monotone, it overflows
  at the end if and only if it overflowed on the way. "Prefix" semantics unchanged.
- Addends of arbitrary sign: the additions must be reordered, so **decide** the semantics
  of a reduction. "Exact total": trap if the mathematical total does not fit (differs only
  for a sum that overflows on the way and then returns, with a correct final value). Wide accumulators for
  `i32` (`i64` lanes), signed overflow counter for `i64`.
- A sum of `u8` / `i8` / `i16` elements into an `i64` always fits (the size of an array is
  bounded by the address space); not `i32` (2^76).
Will be an `ArithFit`-like "deferred check" stamped by sema and read by codegen.

**Remaining work (outside exact overflow):**
1. Full guard (`cargo test --workspace --no-fail-fast`, integration, `-- --ignored`). Re-pin
   `crates/5-stdlib/axle_stdlib/tests/ffi_symbols.rs` (`EXPECTED` / `EXPECTED_ENCODED`) with the
   sizes the test prints; reset the `bench_ir_floor` floor where the wrapping lowers it.
2. Known holes: `as` truncates silently (deliberate choice); build `--emit=object` skips E0605;
   reading a bounded field is ⊤; window in a generic body judged unspecialised (false E0820 possible); arithmetic on bounded values could keep its window (`v + 1` →
   `i32<1..29>`).
3. Tests written for the trap, marked `#[ignore = "guards PlainOverflow::Traps…"]`: to re-run with
   `cargo test -p axle_sema --lib -- --ignored` when `ArithOverflow::PLAIN_OPERATOR` becomes `Traps` again.
4. **Commit by theme** (explicit overflow operators, conversions, bounded types +
   contracts, ranges, sema checks "codegen never breaks", bug fixes, docs); no push without
   request.

**Guard**: full guard green, `check_build_agreement` without divergence, `alloc_balanced` green.
**Size**: L.

### §873 — LICM: `contains_refused_trap` keeps a `_ => {}` on `HirExprKind`

`hir_passes/loops/licm/invariance.rs`: the predicate names only `ArithBinary` and `Unary`, the rest
falls into a wildcard, so a variant that would carry a trap is not flagged by the compiler.
Name all variants (or go through an exhaustive walk) without degrading `is_hoistable_load`.
**Guard**: one test per trapping variant in `invariance.rs`. **Size**: S.

### §874 — Two doors build a `CheckedIntNarrowing`

`hir_builder/expr/dispatch/calls/intrinsics/checked_narrow.rs` (`narrowChecked<T>` / `T.exact`, judges
against the type's range) and `hir_builder/expr/coerce/window_store.rs` (marks an unproven store,
judged later by the window proof) build the same `HirCastExpr` with different semantics. Extract only the node's constructor, not the decision. **Guard**: the tests of `checked_narrow.rs` and `window_contract.rs` stay green. **Size**: S.

### §875 — Methods on the value read in `hir_analyses/bounds/range`

`carry.rs` (`operand_claim`, `arg_slot`, `proven_fit`), `narrow.rs`, `counter.rs` and
`driver.rs` (`bound_within_type`) are free functions whose subject is a value
(`ProvenRange`, `ArithKind`, `Interval`): to make them methods of these types (CONV-041); those which pass a context stay free. **Guard**: `cargo test -p axle_sema`. **Size**: M.

### §876 — `HirType::Bounded { .. }` arms added by hand

A dozen exhaustive lists (`layout_query.rs`, `shared_array.rs`, `value_gestures/contract.rs`,
`copy_shape.rs`, `slot_ownership.rs`, `subst.rs`, `field_cleanup.rs`, `reclaimable_ty.rs`,
`bounds/mod.rs`) carry their own `Bounded` arm: to be replaced by a `peel_bounds()` at entry where
the arms are identical. **Guard**: the tests of these modules. **Size**: M.

---

## Open items consolidated from the audits

Open findings the `.claude/audit/` and `.claude/ideas/` documents carried, verified against the
code when they were moved here. Each entry names the guard that keeps it fixed.

### §907 — Primary constructor in the class header (`class Point(pub x : i32)`) 🟡

REPRO: `class Point(pub x : i32, pub y : i32) { … }` is not parsed: the class header takes only `extends` and the `:` trait list, and the fields must be declared in the body with an explicit `constructor(…)` assigning each `self.x = x`. The LSP test `crates/6-tools/axle_lsp/tests/code_actions_gen.rs:L88-L105` still builds `class Point { x : i32 y : i32 }` with no header parameters.

**Needs explicit user approval before any work: new syntax (rule: never add syntax without approval).** The review proposes it (D7, §3.13); the decision is open.

**Guard**: a `compile_fail` sample on the current refusal, then a `compile_pass` sample for `class Point(pub x : i32)` with `Point(1, 2)` once approved; the sample pair must go red before the parser change.

**Where**: `crates/1-frontend/axle_parser/src/declarations/structs/class.rs` (class header), a synthesised constructor in sema (`hir_builder` class lowering), the formatter arm in `crates/6-tools/axle_fmt`, docs `docs/public/recipes/oop.md` and `docs/internal/language/` after approval.

**Size**: M

**Source**: `.claude/audit/decisions/2026-11-23-syntax-review-v0.23.md`, D7 (section 3.13 and the synthesis table). Not in the ledger before this entry.

### §909 — Read-only handle: `Shared<readonly T>` (write through a shared handle is unchecked) 🟡

REPRO (the review's claim, NOT reproduced in this lot: no build is run here, to be confirmed by running the sample): `class Cache { pub hits : i32; fn record(mut self) : void { … } }` with `let c : Shared<Cache> = share new Cache();`: `c.hits = 1` and `c.record()` compile through the handle; no `Shared<readonly T>` form exists (`grep Shared<readonly` in `.claude/roadmap`, `docs/public`, `docs/internal` is empty; `readonly` is a field modifier only, `crates/1-frontend/axle_parser/src/declarations/structs/class.rs:241`). Two tasks writing one field through the handle are a race that the compiler does not detect.

**Needs explicit user approval before any work: new syntax (`share readonly x`, `Shared<readonly T>`).** The review's D6 second half (§3.4 fuite 4).

**Guard**: a `compile_fail` sample `readonly_shared_handle_field_write.axle` (pair with the existing `tests/samples/compile_fail/ownership/readonly_shared_param_field_write.axle` for the parameter case), red before the change.

**Where**: `crates/1-frontend/axle_parser/src/expressions/ownership_verb.rs` (verb), the type in `crates/0-base/axle_ast` and the readonly check in `hir_checks/ownership/receiver_mut.rs`.

**Size**: M

**Source**: `.claude/audit/decisions/2026-11-23-syntax-review-v0.23.md`, section 3.4 (fuite 4, remedy 4) and D6. Not in the ledger before this entry.

### §911 — One copy verb `copy x` for every copyable type (class, array, `Shared`, `string`) 🟢

REPRO: today `copy` works on structs; an array copies through `[...xs]`, a class through its own `clone()` method, a `Shared` through an implicit ref-bump; `copy h` on a class is not a uniform protocol. Grep: `[...` spread in `crates/1-frontend/axle_parser`, `clone()` in `.claude/roadmap/features.md:3328-3351`. The review asks `copy x` as the universal gesture, with `[...xs]` deprecated as sugar.

**Decision to take first** (semantic change of the copy verb; syntax change needs approval).

**Guard**: a `compile_pass` sample that copies each of the four kinds through `copy x` and checks the copy is independent, plus a `compile_fail` for an uncopyable type.

**Where**: `crates/1-frontend/axle_parser/src/expressions/ownership_verb.rs`, the copy lowering in `crates/2-sema/axle_sema_lowering/src/hir_builder/expr/mem/`.

**Size**: L

**Source**: `.claude/audit/decisions/2026-11-23-syntax-review-v0.23.md`, section 3.4 (remedy 5).

### §912 — Rounding family: one name per op (`round`, `floor`, `ceil`, `trunc`) instead of `floorToInt` / `ceilToInt` / `truncToInt` 🟢

REPRO: `crates/5-stdlib/axle_stdlib/axle/numeric/math.axle:368-383` defines `x.truncToInt()`, `x.floorToInt()`, `x.ceilToInt()` next to `x.round() : i64`: two families of names for four siblings. Not in the ledger (grep `floorToInt` in `.claude/roadmap/`: no hit); §512 covers the size/length naming, not this family.

**Needs a decision and a deprecation path first (public stdlib name, user-visible).**

**Guard**: a `compile_pass` sample calling each of `round`, `floor`, `ceil`, `trunc` on a negative and a boundary value (saturation), and the deprecated `floorToInt` form still accepted with a warning until the rename lands.

**Where**: `crates/5-stdlib/axle_stdlib/axle/numeric/math.axle`, the native half in `crates/5-stdlib/axle_stdlib/native/`, the public page `docs/public/` numeric reference (generated; do not hand-edit).

**Size**: S

**Source**: `.claude/audit/decisions/2026-11-23-syntax-review-v0.23.md`, section 3.14 (Rounding row).

### §913 — `const` as a local binding (`const x : T = v;` inside a body is refused) 🟢

REPRO: `fn f() : i32 { const k : i32 = 3; return k; }` is refused: the refusal `ERR_CONST_LOCAL_IS_LET` (`crates/1-frontend/axle_parser/src/messages.rs:383`, per the review's D1 table; `statements/mod.rs`). Not in the ledger (grep `const local` in `.claude/roadmap/`: no hit). The review proposes folding it like file-scope constants for layout temporaries.

**Decision first**: the keyword exists; the change is its scope (semantics), not a new spelling.

**Guard**: a `compile_pass` sample with a local `const` folded at compile time (an `i32` used as an array length), and the current refusal kept as a `compile_fail` for a non-constant initialiser.

**Where**: `crates/1-frontend/axle_parser/src/statements/mod.rs`, `crates/2-sema/axle_sema_lowering/src/hir_builder/stmt/var_decl.rs` (the binding), const folding in `hir_builder/pre_passes/`.

**Size**: S

**Source**: `.claude/audit/decisions/2026-11-23-syntax-review-v0.23.md`, section 3.15 (item 2) and D1 table row 3.1.

### §914 — Parser scoria: nested type declarations (E0705), or-pattern bindings (E0001), `>>>=` lexed 🟢

REPRO (three items, grouped; each is a separate fix): (a) a `class` or `struct` declared inside a function or class body is refused with E0705 (`crates/2-sema/axle_sema_core/src/error/msg/unsupported.rs:96,103`); (b) `Some(x) | None` is refused with E0001 (`or_pattern_binding`, `crates/2-sema/axle_sema_core/src/error/msg/flow.rs:284`) even though a Rust-style rule ("every branch binds the same names and types") would accept it; (c) `>>>=` still lexes as a compound token (`crates/1-frontend/axle_lexer/src/token.rs:282`), which the review asks to refuse with a hint. None is in the ledger (grep `E0705`, `or-pattern`, `>>>=` in `.claude/roadmap/`: no hit).

**Guard**: per item, a `compile_pass` (nested class in a function body; or-pattern with the same bindings) or a `compile_fail` with the hint (`>>>=`), each red before its fix.

**Where**: (a) `crates/2-sema/axle_sema_lowering/src/hir_builder/`, the type-declaration lowering; (b) `crates/2-sema/axle_sema_core/src/error/msg/flow.rs:284` (the refusal site; the binding check that raises it is to be located with findery); (c) `crates/1-frontend/axle_lexer/src/token.rs`.

**Size**: M (a and b), S (c)

**Source**: `.claude/audit/decisions/2026-11-23-syntax-review-v0.23.md`, section 3.15 (items 3, 5, 18), and the decisions register P2-3, P2-5, P2-18.

### §948 — Field and class annotations are parsed and dropped: no ORM, no reflection by annotation 🟡

`HirField` and `HirTypeDef::Class` carry no attribute list, while the AST keeps `Annotation`s on `StructField` and `Declaration`. Any annotation on a field (`@Column("user_id") id : i64`) is validated by no one and lost at lowering, so no feature that reads annotations per field (an ORM mapping, a reflection table) can be written. The design is in `.claude/audit/proposals/annotations/04-reflexion.md`; the decision to build it is a language decision, not a consolidation one (see `annotations/README.md`).

Repro: `class User { @Column("user_id") pub id : i64; }` compiles and the annotation is gone at HIR level (no field in `HirField` to read it from).

**Guard**: a sema test that reads the annotation of a field back from the HIR once the field carries it, and a `compile_fail` sample for an unknown annotation on a field (refused, not dropped).

**Where**: `crates/0-base/axle_hir/src/program/model/` (`HirField`, `HirTypeDef::Class`); `crates/2-sema/axle_sema_lowering/src/hir_builder/annotation/` (the site table).

**Size**: L

**Source**: `.claude/audit/proposals/annotations/01-etat-actuel.md` (mechanism C, I-5).

### §970 — The concurrency join and channel surface is not built: `TaskGroup`, `Task` combinators, generic `Chan<T>` with sender counting 🟠

The design's joining and channel surface is missing. `TaskGroup` does not exist in any crate; `Task::any`, `Task::race` and `Task::settled` do not exist; only `Async::all` (a `Future<T[]>`) is shipped. The shipped channel is `Channel` with `UnboundedChannel` and `BoundedChannel`, and carries only `i32`; there is no sender count, so a channel never closes on its own and every producer must send a sentinel.

- **Repro (absent)**: `let g = new TaskGroup();` is an unknown class name. `new Chan<string>()` is an unknown class name.
- **Repro (channel)**: `concurrent.axle` has `class UnboundedChannel : Channel` (line 183) and `class BoundedChannel : Channel` (line 224); `__axle_stdlib_concurrent_UnboundedChannel_send(handle: i64, value: i32, …)` (`native/concurrent/channels.rs:242-249`). A channel of strings cannot be written.
- **Missing facts**: (1) a group that owns its spawned tasks and is `Closeable`, so that dropping it without `await` or `cancel` is E0511; (2) `new Chan<T>()` starts with zero senders; `sender()` / `clone()` increment, disposal decrements, and reaching zero closes the channel and wakes the readers; (3) a cancelled `recv()` consumes nothing (the registration and the take are one atomic step, or the deregistration precedes any take); (4) the loser of `Task::any` is cancelled.
- **Guard**: a `compile_fail` sample for E0511 on an unawaited `TaskGroup`; a `compile_pass` sample `concurrency/task_group_join.axle` that awaits 3 tasks in array order; `compile_pass/concurrency/chan_closes_on_last_sender.axle` (a `for (x of ch)` loop ends after 3 producers are disposed); a unit test that a cancelled `recv` leaves the queue length unchanged.
- **Where**: `crates/5-stdlib/axle_stdlib/axle/concurrent/concurrent.axle`, `crates/5-stdlib/axle_stdlib/native/concurrent/`, `crates/4-runtime/axle_runtime/src/concurrency/coro/join.rs`, `axle_runtime/src/channel`.
- **Size**: L.
- **Source**: `.claude/audit/proposals/concurrency/axle-concurrence-spec.md` §5.2, §6, §7, §10 R1, §15.7, §16.

### §971 — No supervisor for a blocking FFI call, no FFI stack switch, no user-level cancellation 🟠

Three runtime pieces of the spec are absent: the supervisor that replaces a carrier stuck in an `extern "C"` call (case C), the switch to a system stack at that boundary, and `cancel()` with `CancelledException` observed at suspension points.

- **Repro**: a `spawn` task that calls a 200 ms blocking `extern "C"` call occupies its carrier for the whole call; a second spawned task scheduled on the same carrier waits for it. Nothing samples the carrier.
- **Missing facts**: a per-carrier "inside an external call" flag and progress counter set at the `extern "C"` boundary; a supervisor that creates a replacement carrier past the threshold (10 ms default, kept until measured); a cancellation flag checked at each suspension point, raising `CancelledException`.
- **Guard**: `compile_pass/concurrency/blocking_ffi_does_not_freeze_peers.axle` (two spawned tasks, one blocked in FFI, the other finishes within its deadline) and a `cancel()` sample where a cancelled `recv` raises.
- **Where**: `crates/4-runtime/axle_runtime/src/concurrency/carrier/`, `concurrency/stack/`, and the `extern "C"` lowering in `crates/3-codegen/axle_codegen/`.
- **Size**: L.
- **Source**: `.claude/audit/proposals/concurrency/axle-concurrence-spec.md` §2.2, §10 R3, §15.4, §15.5, §15.6, §18 b.

### §972 — `synchronized (a, b)` is refused; the shipped `Thread` lacks the spec's surface (priority, pin, name) 🟡

- **Repro**: `synchronized (from, to) { }` is a parse error at the comma: `parse_synchronized` (`crates/1-frontend/axle_parser/src/statements/jumps.rs:62-81`) takes one lock expression.
- **Second fact**: the spec puts `Thread` in `std::sys`; the shipped `class Thread` (`axle/concurrent/concurrent.axle:59`) has `run` / `create` / `join` and no `priority`, `pin` or `name`. The E0722 call-chain diagnostic of §11.2 is not verified in the current message.
- **Decision recorded**: priorities are a property of the task at launch, not a second type (spec §18 f). Deferred.
- **Guard**: a `compile_pass` sample `concurrency/synchronized_two_locks.axle` taking `(a, b)` in both argument orders without deadlock under 2 threads; a `compile_fail` parser sample for the refusal.
- **Where**: `crates/1-frontend/axle_parser/src/statements/jumps.rs`, `crates/2-sema/axle_sema_lowering/src/hir_builder/stmt/synchronized.rs`, `axle/concurrent/concurrent.axle`.
- **Size**: M.
- **Source**: `.claude/audit/proposals/concurrency/axle-concurrence-spec.md` §8.1, §9.2, §11.2, §18 f.

### §980 — Inline LLVM IR block `llvm<T>(…) { … }` inside `unsafe` 🟠

The stdlib routes some functions through libm or FFI where an LLVM intrinsic would be faster, and a developer has no escape hatch for hand-tuned IR. The construct is absent from the tree: no `llvm` token, no `ExpressionKind::LlvmInlineIr`, no `HirExprKind::InlineLlvm`, no codegen lowerer.

The decided design splits it. Sema types the boundary (named inputs, one blittable result type, an `unsafe` gate that reuses `ctx.in_unsafe()`), stamps `result_ty`, and never reads the body. Codegen wraps the verbatim body in a synthetic `alwaysinline nounwind` function, parses and verifies it through `axle_codegen_llvm_kernel`, links it and calls it. A malformed body must end as a typed `CodegenError`, never a panic. The v1 charset limit (no `#`, `$`, `\` in the body) is part of the design.

MINIMAL REPRO: `unsafe { llvm<f64>(x: f64, y: f64) { %s = fadd double %x, %y  ret double %s } }` is not accepted, because `llvm` lexes as an identifier and no form matches it. The same block outside `unsafe` gets no dedicated diagnostic.

MISSING FACT: the unsafe-gate `E0xxx` code is not allocated; the body-verifier diagnostic has no `error::msg` factory yet; the new HIR variant is a positional-bincode schema change (`CURRENT_SCHEMA_VERSION` bump and its `METADATA_VERSIONS.md` entry).

**Guard**: a `compile_pass` sample whose `fadd` block result is checked end to end in the run corpus; `compile_fail` samples for a block outside `unsafe`, an input type mismatch, a non-blittable result and a malformed body.
**Where**: `crates/1-frontend/axle_lexer/src/token.rs`, `keywords.rs`; `crates/1-frontend/axle_parser/src/expressions/prefix.rs`; `crates/0-base/axle_ast/src/expression/mod.rs`; `crates/0-base/axle_hir/src/expr/mod.rs`; `crates/2-sema/axle_sema_lowering/src/hir_builder/expr/inline_llvm.rs`; `crates/3-codegen/axle_codegen_lowering/src/inline_llvm/mod.rs`; `crates/3-codegen/axle_codegen_llvm_kernel` (link entry).
**Size**: L
**Source**: `.claude/audit/proposals/language/inline-llvm-block.md`

### §984 — `T[]` aliases on assignment while `T[N]` copies: one rule, or a documented split 🟡

`let mut b = a; b[0] = 9; return a[0];` aliases on `i32[]` (refcount 9) and copies on `i32[4]` (refcount 1). The spelling decides today, and a large `T[N]` copied at assignment sits on the stack. A decision of language semantics comes first.

MISSING FACT: the decision (unify, or document the split), then the stamp of the copy-or-alias choice that codegen reads.

**Guard**: a `compile_pass` per shape with the observed value, and the docs page updated in the same commit.
**Where**: the assignment lowering in `crates/2-sema/axle_sema_lowering/src/hir_builder/` and the aggregate copy in codegen.
**Size**: M
**Source**: `.claude/audit/reviews/language-review-findings-2026-11.md` (§5, §7 item 3)

### §991 — `use` gives a module and a symbol the same syntax; the reader needs the module list to tell them apart 🟡

`use std::io;` (module) and `use std::io::File;` (symbol) share one syntax, so the reader cannot tell which one a line imports without the list of library modules. The concept index needs two entries to explain it. The review's verdict: make the rule that already holds in practice (import a module for its free functions, a symbol for a type) the syntax itself, for example `use module std::text;` and `use type ArrayList;`.

MISSING FACT: a language decision between a keyword-marked form and the current one; then the parser and the resolution of the two forms.

**Guard**: a `compile_pass` for each form, a `compile_fail` for a `use` of a module written in the type form, and the docs page of the imports updated in the same commit.
**Where**: `crates/1-frontend/axle_parser/` (`use` declarations) and `crates/2-sema/axle_sema/` (name resolution of imports).
**Size**: M
**Source**: `.claude/audit/reviews/LANGUAGE_REVIEW_04_VERBOSITE_2026-10-14.md` (section "Le `use` qui est un symbole ou un module")

### §992 — `Console::println` duplicates the prelude `println` 🟢

Two spellings of one builtin: the scaffold of `axle new` writes `Console::println(…)`, the quick-start recommends `println(…)`. The review's verdict: keep `println` alone, or give `Console` members that the builtin does not have (for example `Console::read`, `Console::readLine`, a terminal width). A class that only duplicates a prelude word teaches the reader there are two things where there is one.

MISSING FACT: the decision (remove the class, or give it members the prelude lacks).

**Guard**: a sample that calls the surviving spelling, and the scaffold template of `axle new` updated to match.
**Where**: the prelude (`prelude.toml` policy), the `Console` declaration in the stdlib, and the `axle new` scaffold.
**Size**: S
**Source**: `.claude/audit/reviews/LANGUAGE_REVIEW_04_VERBOSITE_2026-10-14.md` (section "Les redondances")

### §993 — Annotation pages do not say what happens when the annotation is left out 🟢

The review asks, for each performance annotation (`@vectorize`, `@unroll`, `@float(fast)`, `@inline`, `@heat`), to write what happens if it is not written: the only information that lets a developer decide when to reach for it. Today the tour lists them under "Performance hints" at the end of the page.

MISSING FACT: the per-annotation text (the default behaviour without it), written for each annotation.

**Guard**: the docs page of the annotations carries the default-behaviour line for each annotation (checked by the doc check on that page).
**Where**: `docs/public/` (the performance hints section of the language tour) and `docs/internal/language/` (annotations).
**Size**: S
**Source**: `.claude/audit/reviews/LANGUAGE_REVIEW_04_VERBOSITE_2026-10-14.md` (section "Les annotations")

### §994 — `s.length` counts code points and `s.byteLength` counts bytes: the short word is the surprising one 🟢

The property that counts code points is named `length`, the one that counts bytes is `byteLength`. The review asks for `charCount` / `byteCount`, which says what each one counts. This is a breaking rename, to be done in a batch with its aliases.

MINIMAL REPRO: `let s : string = "é"; return s.length;` (expected 1 code point), `s.byteLength` (2 bytes). Re-measure on the binary before renaming.

MISSING FACT: the batch and the alias policy (the stem of a stdlib method is the mangling key, so the rename changes symbols).

**Guard**: a `compile_pass` on both properties with the new names, the old names kept as deprecated aliases for one version.
**Where**: `crates/2-sema/axle_sema_lowering/src/hir_builder/` builtin properties (`builtin_properties.rs`), the stdlib text documentation.
**Size**: S
**Source**: `.claude/audit/reviews/LANGUAGE_REVIEW_02_NOMENCLATURE_2026-10-14.md` (point 2, summary 6)

### §995 — File-level `const` is a synonym of `let` at the same level: remove `const` 🟢

The review says the two spellings are synonyms "there and nowhere else" and asks to remove the older one. Keeping both gives the reader two words for one concept.

MISSING FACT: the decision (which spelling survives; the review proposes `let`).

**Guard**: a `compile_fail` sample for the removed spelling with its diagnostic, and a `compile_pass` on the surviving one.
**Where**: the keyword table (`crates/1-frontend/axle_lexer/src/keywords.rs`) and the file-level declaration parser.
**Size**: S
**Source**: `.claude/audit/reviews/LANGUAGE_REVIEW_02_NOMENCLATURE_2026-10-14.md` (keywords table, summary 5); also `LANGUAGE_REVIEW_04_VERBOSITE_2026-10-14.md`

### §996 — `Random`, `Async`, `Float`, `Char`, `Console` are namespaces dressed as classes 🟡

They are classes with no user state that carry only `static fn` members. The convention document calls them a deliberate exception. The primitive receiver gate now admits `f32`, `char` and the unsigned widths, so `Float` and `Char` remain only for the producers (`Float::parse`, `Char::fromI32`). The review's verdict: keep them only where they earn their own members; otherwise a namespace or a free function is simpler, and `Console` duplicates `println`.

MISSING FACT: the decision per class (namespace, free function, or class with members); the producers of `Float` and `Char` need a home.

**Guard**: each class that is kept keeps a `compile_pass`; each one removed keeps the prelude word with a `compile_fail` for the old form.
**Where**: `crates/5-stdlib/axle_stdlib/axle/prelude.toml` (`builtin_classes`), `crates/5-stdlib/axle_stdlib/axle/text/boxing.axle` (`class Float`, `class Char`).
**Size**: M
**Source**: `.claude/audit/reviews/LANGUAGE_REVIEW_02_NOMENCLATURE_2026-10-14.md` (point 6, section "Les fausses classes")

### §997 — `i64` has no octal rendering, while `i32` has `toHex`, `toBin` and `toOct` 🟢

The radix wrappers exist for `i32` and the unsigned widths, but `i64` has none for octal. The source comment states that none was added because the migrated facade never had one.

MINIMAL REPRO: `let n : i64 = 8; return n.toOct();` is refused (no such method on `i64`), while `let n : i32 = 8; n.toOct();` compiles (re-measure).

**Guard**: a `compile_pass` sample calling `toOct` on an `i64` with its expected text.
**Where**: `crates/5-stdlib/axle_stdlib/axle/text/boxing.axle` (the `i32` / `i64` radix section) and `axle_hir_core::primitive_methods`.
**Size**: S
**Source**: `.claude/audit/reviews/LANGUAGE_REVIEW_02_NOMENCLATURE_2026-10-14.md` (point 7)

### §998 — Collections name the same act differently: `length` property against `size()` method, and `dispose()` meaning a logical clear 🟡

`string.length` and `arr.length` are properties while `ArrayList.size()` is a method, so the reader must know the type of the receiver before knowing whether there are parentheses. `StringBuilder.dispose()` is documented as "logical clear — the buffer is not released", while the word means release everywhere else; the resource vocabulary has four verbs for releasing.

MISSING FACT: the surface decision (one spelling for the length of a collection, one meaning for `dispose`), then the rename with its aliases.

**Guard**: a `compile_pass` per collection kind with the chosen spelling; the stdlib documentation pages updated in the same commit.
**Where**: `crates/5-stdlib/axle_stdlib/axle/text/text.axle` (`dispose`), `axle/collections/` (`size`), `builtin_properties.rs` (`length`).
**Size**: M
**Source**: `.claude/audit/reviews/LANGUAGE_REVIEW_02_NOMENCLATURE_2026-10-14.md` (points 1 and 5)

### §999 — `ArrayList`, `HashMap`, `HashSet` and `Path` need an import in every file, while `Future` is in the prelude 🟢

§300 covers `Thread` alone. The review's counter-argument: the language already keeps `sqrt`, `round`, `pow` out of the prelude because a program may define them; that argument does not apply to `HashMap` or `Thread`, and only marginally to `ArrayList` and `Path`. The review asks to measure the import cost (in smalt, `use` opens almost every file) before deciding.

MISSING FACT: the decision on the prelude policy for collections and `Path`, and the measure of the import cost on a real library.

**Guard**: a `compile_pass` program using each name with no `use` line, once the decision admits it; a `compile_fail` for the names kept out.
**Where**: `crates/5-stdlib/axle_stdlib/axle/prelude.toml`.
**Size**: S
**Source**: `.claude/audit/reviews/LANGUAGE_REVIEW_02_NOMENCLATURE_2026-10-14.md` (section "Le prelude")

### §1000 — Declarative refinement contracts (`@requires`, `@ensures`, `@non_null_when`) checked by the flow engine 🟠

No contract surface exists in the tree: the lexer, parser, AST and HIR have no `@requires`, `@ensures`, `@effect` or `@non_null_when`, and there is no `ContractSet` or `RefinementEnv`. The inference half of the same machinery exists (the difference-bound domain, the interval domain, the obligation store, the flow-sensitive consumer in `hir_analyses/bounds/relational/`), so the declarative layer is what is missing: a contract the compiler checks, instead of a fact it must rediscover.

MINIMAL REPRO: `l.get(i)` returns `T | null` even when `i >= 0 && i < l.size()` is proven at the call site; the caller pays the tagged representation and the `??` branch. Expected once `@non_null_when(index >= 0 && index < self.size())` exists: the call is refined, the tag is dropped.

MISSING FACT: the normalised `Contract` IR on `HirFunction`, the `refined` stamps read by codegen (`proven_non_null`, `bounds_proven`, `divisor_nonzero`), and the schema bump of the stdlib blob for the new field.

Staged in three stages (2 to 4, each shippable on its own, each only narrowing): stage 2 is the intra-procedural non-null refinement with `@non_null_when` and `removeAt` invalidating the fact; stage 3 is the general attribute surface with `@requires`, `@ensures`, `@effect`, `@transitions`, the watchdog and the verification of contracts; stage 4 is inter-procedural propagation of `@ensures`. §485 (range types) mentions the same plan (its §4.4) but does not own it.

**Guard**: `compile_pass` samples of the refined `get` that run and return the right value; `compile_fail` for an unmet `@requires` (E0xxx to allocate); a cross-pass invariant "a removeAt between proof and use drops the fact"; a discharge fuzz target against a brute-force oracle on small integer domains.
**Where**: `crates/1-frontend/axle_lexer/src/token.rs` (`Token::At`), `crates/1-frontend/axle_parser/src/declarations/derive/` (attribute parser), `crates/0-base/axle_hir/src/program/model/functions/function.rs` (`HirFunction`), `crates/2-sema/axle_sema_passes/src/hir_analyses/` (a `refinement` pass row), `crates/3-codegen/axle_codegen/` (the stamp reads).
**Size**: L
**Source**: `.claude/audit/proposals/types-and-contracts/refinement-contracts.md`

### §1002 — Type aliases are not transparent: `type UserId = i64;` builds a one-field struct 🟡

`type UserId = i64;` creates its own `TypeId` and codegen materialises a struct with one field that wraps the target. It is neither a zero-cost synonym (which everyone expects from the word "alias") nor a named newtype. The review's verdict: make the alias transparent, or name it `newtype`, which is what it is.

MISSING FACT: the surface decision (alias transparent, or the word `newtype` for the wrapper); then the lowering of `type` accordingly.

**Guard**: a `compile_pass` where an alias is passed to a function taking the target type, with the exit value pinned; a `compile_fail` for a newtype passed where its target is expected.
**Where**: `crates/2-sema/axle_sema_lowering/src/hir_builder/` (type alias lowering), `crates/3-codegen/axle_codegen_lowering/src/types/decl_types.rs` (the one-field struct).
**Size**: M
**Source**: `.claude/audit/reviews/LANGUAGE_REVIEW_01_SYNTAXE_2026-10-14.md` (section "Types")

### §1003 — `@derive` is refused on a `struct`, so value types such as `Vec3`, `Mat4` and `Rect` get no derived `equals` 🟡

`@derive` applies only to a concrete class: E0012 refuses it on a `struct`, an `enum`, a `fn`, an `exception` and a generic class. The diagnostic is clean; the missing capability is real: value types have to write `equals` by hand or do without it.

MISSING FACT: the decision to allow `@derive` on value types (`struct`, `enum`) with the same derivation rules, or to keep the refusal and document the manual form.

**Guard**: a `compile_pass` with `@derive(Eq)` on a `struct` and a `compile_fail` on an unsupported kind (the E0012 path kept).
**Where**: `crates/1-frontend/axle_parser/src/declarations/derive/` and the derive rules in sema.
**Size**: M
**Source**: `.claude/audit/reviews/LANGUAGE_REVIEW_01_SYNTAXE_2026-10-14.md` (section "Traits et génériques")

### §1004 — Failure channels and mutation return conventions are not one rule: an index fails four ways, and containers return four kinds of result 🟡

The same out-of-bounds index crosses the library through four channels: `xs[3]` aborts the process (uncatchable), `xs.get(3)` returns `null`, `xs.set(3, 7)` returns `false` and writes nothing, `xs.removeAt(3)` throws a checked `IndexOutOfBoundsException`. Container mutations also differ: `add` returns a `bool` that cannot be false, `put` returns nothing, `pop` a nullable, `removeAt` an exception. `??` and `getOrDefault` coexist on every read. The review's rule: absence = nullable, bug = abort, recoverable condition = `!`; one intention, one channel.

MINIMAL REPRO: `let xs : ArrayList<i32> = new ArrayList<i32>(); xs.add(10); let a = xs[3];` (abort), `let d = xs.removeAt(3);` (checked throw), `let b = xs.get(3);` (null).

MISSING FACT: the surface rule (which family owns which channel), then the renames with their aliases (for example `at` / `removeAtChecked` for the checked access).

**Guard**: a `compile_pass` per channel with the expected result; one `compile_fail` where a checked access is used without `!`.
**Where**: `crates/5-stdlib/axle_stdlib/axle/collections/` (`arraylist.axle`, `hashmap.axle`), `crates/5-stdlib/axle_stdlib/axle/text/` (conversions).
**Size**: M
**Source**: `.claude/audit/reviews/axle-api-incoherences-2026-11.md` (API-14, API-41, API-42, API-43)

### §1005 — Several grammars say the same thing differently 🟢

Each is a small surface inconsistency, reported by example: a `;` after the handler's last expression changes it from a value to a statement (E0001, the catch-all diagnostic); `throw NotFound(path)` works while `throw new NotFound(path)` is refused; `if 1 < 2` and `if (1 < 2)` both parse, and the formatter normalises one; a variant is written bare inside `match` and qualified elsewhere; `!` separates error types by comma, while `catch` and `| null` use a pipe; `@derive(...)` is positional, `@vectorize(width: 4)` uses a colon, `@link(symbol = ...)` uses equals; the enum backing sits in the supertype list (`enum Level : i8, Area`).

MISSING FACT: one accepted form per construct, decided item by item. The review's targets: the pipe for every union, `key: value` for named `@` arguments, and `enum Level(i8) : Area`.

**Guard**: a `compile_fail` per refused duplicate with its message, and a `compile_pass` per kept form; the formatter test for the normalised forms.
**Where**: `crates/1-frontend/axle_parser/` (expression and declaration parsers), `crates/6-tools/axle_fmt/` (normalisation).
**Size**: S
**Source**: `.claude/audit/reviews/axle-api-incoherences-2026-11.md` (API-15, API-16, API-24, API-28, API-32, API-34, API-36)

### §1006 — A `use` is valid only while the last segment of its path is unique in the whole library 🟡

`use std::math;` works while `math` is unique in the stdlib; a second `math` module in a dependency makes the same line fail (E0014) without any local line having changed. The validity of an import depends on global state, which is the non-locality the module system exists to prevent. The review's target: the full path only.

MINIMAL REPRO: a second module whose last segment is `math` next to `std/numeric/math`; `use std::math;` then fails.

MISSING FACT: the decision to drop short-path resolution, or to make the ambiguity an explicit error at the import site.

**Guard**: a multi-crate `compile_fail` where two modules share a last segment and the short `use` is refused with a message naming both paths.
**Where**: the `use` resolution in `crates/2-sema/axle_sema/` (module lookup) and the stdlib module table.
**Size**: S
**Source**: `.claude/audit/reviews/axle-api-incoherences-2026-11.md` (API-33); `.claude/audit/reviews/LANGUAGE_REVIEW_01_SYNTAXE_2026-10-14.md` (Modules and FFI)

### §1007 — `mut` on several parameters does not promise exclusive writes, while the name reads as Rust's `&mut` 🟡

`fn f(mut a : C, mut b : C)` called as `f(c, c)` compiles and writes through both names. The code is conservative (no `noalias` without a sole `own`), so there is no miscompile, but the word `mut` lies about its contract for a reader from Rust. The review offers two targets: write it down, or name the exclusivity (`unique a : C`, proven, versus `mut`, non-exclusive).

MINIMAL REPRO: `class C { pub n : i32; constructor() { self.n = 0; } }`, `fn f(mut a : C, mut b : C) : void { a.n = 1; b.n = 2; }`, `let c = new C(); f(c, c); return c.n;` (returns 2).

MISSING FACT: the decision (document the non-exclusive `mut`, or add a `unique` qualifier and its proof).

**Guard**: a `compile_pass` pinning the observed result; the docs page of parameters states the contract in the same commit.
**Where**: parameter prefixes in `crates/1-frontend/axle_parser/` and the ownership facts in `crates/2-sema/axle_sema_facts/`.
**Size**: S
**Source**: `.claude/audit/reviews/axle-api-incoherences-2026-11.md` (API-09)

### §1008 — `join()` on a valid thread handle raises a checked exception on the happy path 🟡

`t.join()` is refused without `! IllegalStateException` or a `try` (E0005), although a join on a valid handle succeeds. The exception is meant for a double join. The review's target: `join` infallible on a valid handle, and the throw reserved for the double join with a distinct error type.

MINIMAL REPRO: `let t : Thread = Thread::run(work); t.join(); return 0;` (E0005 on `join`, may raise `IllegalStateException`).

MISSING FACT: the decision on the double-join error type, then the signature change of `join`.

**Guard**: a `compile_pass` that joins once without a declaration; a `compile_fail` for a double join with the distinct error.
**Where**: `crates/5-stdlib/axle_stdlib/axle/concurrent/` (`Thread`), the thread runtime join.
**Size**: S
**Source**: `.claude/audit/reviews/axle-api-incoherences-2026-11.md` (API-19)

### §1009 — `E0001` is used for eight unrelated diagnostics, so no editor or team can cite one 🟡

A non-exhaustive `match`, a struct payload refused in an `enum`, a range with mixed kinds of bounds, a `catch` handler with no value: all report `E0001`. The review's target: one code per diagnostic (the format `E0501-use-after-move` shows it is feasible).

MINIMAL REPRO: `match c { SPACE => 1 }` (E0001, non-exhaustive); `enum E { P(S) }` with a struct `S` (E0001); `match c { 'a'..9 => 1 }` (E0001); `let x = parse(t) catch e { print("x"); };` (E0001).

MISSING FACT: the code allocation for each cause (the catalogue of `E0xxx` codes), and the migration of the messages.

**Guard**: a `compile_fail` sample per cause, each pinning its own code.
**Where**: `crates/2-sema/axle_sema_core/src/error/` (the code catalogue) and the sites that raise `E0001` for these causes.
**Size**: M
**Source**: `.claude/audit/reviews/axle-api-incoherences-2026-11.md` (API-35)

### §1010 — Writing to the console has four entry points for one verb, with no rule for choosing 🟢

`print` and `println` are pre-imported builtins, `Console::print` and `Console::println` are runtime-class members, and `w.print` is a stream method. A beginner does not know which is "the right one". The review's target: one entry point per intention (`println` for the console, a `Console.errorln` for errors, a `w.println` for a stream).

MINIMAL REPRO: the four lines `print("a"); println("b"); Console::print("c"); w.print("e");` all compile.

MISSING FACT: the decision on the console surface (see also §992 for `Console::println` alone).

**Guard**: a `compile_pass` for each kept entry point; the tour page lists them with one rule.
**Where**: `crates/5-stdlib/axle_stdlib/axle/` (prelude and `Console`), `docs/public/` (the console page).
**Size**: S
**Source**: `.claude/audit/reviews/axle-api-incoherences-2026-11.md` (API-39)

### §1014 — `synchronized` on a `Shared<T>` locks the object's identity, not the type 🟢

`synchronized` on a `Shared<T>` takes the lock of the object the handle designates, so two handles to the same object share one lock, and a handle that is not the designated object shares nothing with it. The review asks for the rule to be written in the surface (the lock is the identity of the object), and checked on a sample.

MISSING FACT: the decision that the monitor belongs to the object (not to the handle or the type), and a sample that shows two handles contending for one lock.

**Guard**: a `compile_pass` where two `Shared<T>` handles to one object enter `synchronized` in turn, with the exit code pinned; the docs page of `synchronized` states the rule.
**Where**: `crates/3-codegen/axle_codegen_lowering/src/concurrency/` (the `synchronized` lowering), `crates/6-tools/axle_cli/tests/integration/synchronized_monitor_ir.rs` (existing IR test).
**Size**: S
**Source**: `.claude/audit/reviews/axle-surface-syntax-review-2026-11.md` (A-05)

### §1039 — No widening multiply (`mulhi`, a 128-bit product) in the language 🟡

The runtime's signed-division magic number (`strength_reduce.rs`) needs the high half of a 64-bit product, and copies `axle_common`'s algorithm only because it must compile as one standalone file. Written in Axle it needs a high-multiply builtin or `u128`. Blocks the conversion of that file (`docs/internal/runtime/migration-to-axle.md`).

Second need (`cubecore`, 2026-12-22): RSA through big integers (each limb product is 64 x 64 -> 128) and the bounded draws of 64-bit random generators. `let x : i128 = 1;` is E0014, `Undefined type: i128`. The high half as a builtin covers both; `u128` as a type is not needed for them.

**Guard**: a `compile_pass` sample whose result is pinned against known products, and the existing `magic_matches_axle_common` test ported.
**Where**: `crates/4-runtime/axle_runtime/src/strength_reduce.rs`, the numeric builtins of sema.
**Size**: M
**Source**: scout hunt of stdlib and runtime natives.

### §1040 — No primitive that builds a string in place 🟡

A native that fills a string buffer (`__stringRepeat`, decimal formatting, the interpolation engine) has no Axle counterpart that writes into a fresh `AxleString` without a copy; without it a conversion adds copies the native avoids.

**Guard**: `--alloc-stats` and an IR floor on a repeat/format bench before and after.
**Where**: `crates/5-stdlib/axle_stdlib/axle/text/`, `crates/5-stdlib/axle_stdlib/native/text/text.rs`.
**Size**: M
**Source**: scout hunt of stdlib and runtime natives.

### §1041 — `extern "C"` cannot import a C-variadic function 🟡

The printf family (`ffi/printf.rs`) is the one place the runtime calls variadic libc; an Axle replacement needs a variadic `extern` declaration. TO CONFIRM against `docs/public/interop/ffi.md`: no variadic form was found.

**Guard**: a `compile_pass` that calls `snprintf` through the declaration, exit code pinned.
**Where**: the `extern` parser and the call lowering of `axle_codegen_lowering`.
**Size**: M
**Source**: scout hunt of stdlib and runtime natives.

### §1042 — No `u16` buffer view for UTF-16 paths 🟡

The Windows half of the file-system shims (about 1,150 lines, 258 of them the UTF-8 to UTF-16 conversion) builds wide strings. Without a `u16` element type for raw buffers, that code cannot move to Axle FFI.

**Guard**: a `compile_pass` writing and reading a `u16` buffer through `ptr<u16>`.
**Where**: `crates/4-runtime/axle_runtime/src/ffi/fs_shims/sys_windows/`.
**Size**: M
**Source**: scout hunt of stdlib and runtime natives.

### §1043 — A function cannot be compiled for a chosen CPU feature set 🟡

The SIMD kernels (`simd_dispatch/{fma,reduce,vmath}.rs`, about 1,200 lines) pick a kernel per CPU level at run time. Axle's `vec<T,N>` expresses the loops but no per-function `target_feature`, so the multi-version selection cannot be written in Axle. Related: §330 (no multiversioning of auto-vectorised loops).

**Guard**: an IR test that two functions of one program carry different `target-features`.
**Where**: annotation table, `crates/3-codegen/axle_codegen_lowering/src/optimization/attrs/`.
**Size**: L
**Source**: scout hunt of stdlib and runtime natives.

### §1066 — No `i32` bit-reverse or rotate builtin, no float to integer bit cast, no string to pointer decay 🟡

Three gaps the stdlib works around with slower code or a native:
- `bitReverse32` and `rotateLeft32` have no `bitreverse_i32` / `rotl_i32` builtin (only the `i64` rotate exists).
- A radix `sortKey` for floats and the `numeric/ieee.axle` stack-slot pun need a `bitcast` intrinsic between a float and an integer of the same width.
- `putByte` and `putStr` write typed buffers through a `bytePtrFromAddr` integer round trip, and `BufferedWriter` cannot hand `fwrite` a string's bytes (§1059): both want a `string` to pointer decay, or `copyFromString` on an array.

**Guard**: a sample per builtin, its IR pinned (`bswap` / `bitreverse` / `fshl`, `bitcast`), and the stdlib call sites switched in the same change.
**Where**: `crates/5-stdlib/axle_stdlib/axle/core/`, `crates/5-stdlib/axle_stdlib/axle/numeric/ieee.axle`, `crates/5-stdlib/axle_stdlib/axle/io/`
**Size**: M
**Source**: scout hunt of stdlib and runtime natives, third pass.

### §1067 — A generic `T` cannot require `Hashable`, so `hash_key` cannot be written for `i32` and `i64` in Axle 🟢

A collection that hashes its key needs a bound on `T` that says the key hashes; without it `hash_key` for the integer keys stays a native or a per-type copy. A bound is new syntax (a trait on a type parameter exists only where the language already allows it): decide with the user before any code.

**Guard**: a `HashMap<i32, V>` sample whose hash is the Axle one, IR pinned.
**Where**: `crates/5-stdlib/axle_stdlib/axle/collections/`, `crates/2-sema/axle_sema/src/`
**Size**: M
**Source**: scout hunt of stdlib and runtime natives, third pass.

### §1068 — The runtime cannot call Axle code, so its pure logic stays Rust 🟡

Decoders in `result_drop` and `types`, the injector predicates, the `cpu_count` arithmetic, the `hash` fold, `strength_reduce`, the printf scanner and the profile dump are pure and convertible, yet callable only from Rust runtime code, which cannot call an Axle function. `cpuid`, `xgetbv` and `madvise` also need a native-binding shim, and per-thread state needs thread-local storage in Axle (§593). Until a mechanism exists for the runtime to call into Axle bitcode, converting these only moves a callee out of reach of its caller.

**Guard**: a runtime test calling one converted leaf through the chosen mechanism, with the symbol set compared before and after.
**Where**: `crates/4-runtime/axle_runtime/src/`, `docs/internal/runtime/migration-to-axle.md`
**Size**: L
**Source**: scout hunt of stdlib and runtime natives, third pass.

### §1113 — `getUnchecked` has no switch that makes it checked again 🟡

A library that wraps `getUnchecked` behind a sealed type (a slice-of-cells container, an id that only its table can build) rests its safety on an invariant written in a comment: a wrong invariant is silent memory corruption, and the test suite cannot tell. `axle build` has no option that turns every `getUnchecked` / `setUnchecked` / unchecked word access into its ordinary checked read (`--help` lists none), so a suite cannot run once with them all armed. The switch itself costs nothing in a release build.

**Shape.** One compile-time constant (a `--features` name, or a `[profile.*]` key) read by the lowering of every unchecked access, which then emits the bounds check of an ordinary `Index`.
**Guard.** A test that builds one program with and without the switch: the unchecked read is absent from the IR in the first case, and an out-of-range index traps in the second.
**Where**: `crates/0-base/axle_hir_core/src/verdict/access/bounds_check.rs`, `crates/6-tools/axle_cli/` (the option).
**Size**: M
**Depends on**: `§1110` to `§1112`: the less a program needs `getUnchecked`, the fewer sites the switch must cover.
**Source**: requested by `ludax` (the voxel renderer), to adopt a sealed `Cells<T>` and a `Table<T>` with private ids; none of it is worth adopting without the switch.

### §1127 — `getUnchecked` is reserved at both ends, so a library cannot re-export it for use in an expression 🟡

`getUnchecked` is reserved, so a library cannot offer it as a plain function under another name: it is used through the statement form `var x = 0; unsafe { x = getUnchecked(a, i); }`. Reported by `ludax`, not re-verified here.

**Shape.** An `unsafe` that is an expression, so the unchecked read can sit inside one.
**Guard.** A sample that reads an unchecked element inside an expression, refused outside `unsafe`.
**Where**: the parser (the expression form), `crates/2-sema/axle_sema_lowering/src/hir_builder/` (the unsafe gate).
**Size**: M
**Source**: requested by `ludax`.

### §1128 — `Mem` has no element-typed views of its own blocks 🟢

A `Mem` block has no view typed `u8`, `u16`, `i32` or `f32` of a given length, so every renderer writes its own word and float casts. Reported by `ludax`, not re-verified here.

**Shape.** Element-typed views on a `Mem` block, bounds-checked against the block's length.
**Guard.** A sample that writes `f32` through a view and reads the bytes back, and an out-of-range view that traps.
**Where**: `crates/5-stdlib/axle_stdlib/axle/` (`Mem`).
**Size**: M
**Source**: requested by `ludax`.

### §1132 — `as` truncates, wraps or saturates, while `T::from`, `T::clamp` and `T::exact` already name the lossy case 🟡

REPRO: `let n : i64 = 300; let b : i8 = n as i8;` compiles and keeps the low byte, as `docs/internal/language/types.md` (the section on `as`) states: it "truncates, wraps or saturates". `i8::from(n)` answers `i8 | null`, `i8::clamp(n)` saturates and `i8::exact(n)` aborts naming the value, so the language holds three spellings that say what is lost and one that does not.

**Needs explicit user approval before any work: it breaks every program that narrows with `as`.** The decision is open: `as` only widens, or `as` stays and the three named spellings are the advice.

**Guard**: a `compile_fail` sample `as_narrowing_is_refused.axle` for `n as i8`, red before the change, and a `compile_pass` sample that spells the same program with `i8::clamp(n)`.

**Where**: the cast lowering under `crates/2-sema/axle_sema_lowering/src/hir_builder/expr/`, `crates/2-sema/axle_sema_lowering/src/hir_builder/expr/primitive_members/convert.rs` (the named spellings), `docs/internal/language/types.md`.

**Size**: L (the corpus narrows with `as` in many places)

**Source**: the syntax review of the design branch, round on conversions.

### §1133 — Starting an OS thread that nobody joins, and joining several, have no written spelling 🟡

REPRO: `docs/internal/concurrency/` does not contain the word `detach`: a program that starts a `Thread` and never joins it has no documented behaviour for the handle's drop, nor for an exception that leaves the thread's function. The proposals on the design branch write `thread f(x)`, `detach thread f(x)` and `await all xs`, none of which has a decision.

**Needs explicit user approval before any work: new words.** First write the semantics (what a dropped handle does, where an uncaught exception of a detached thread goes), then choose the spelling.

**Guard**: a sample that starts a thread and drops its handle, with its exit behaviour fixed by the page, before any new word.

**Where**: `docs/internal/concurrency/thread-world.md`, the `Thread` class under `crates/5-stdlib/axle_stdlib/axle/concurrent/`, then the lexer and `crates/1-frontend/axle_parser/src/expressions/prefix.rs`.

**Size**: M

**Source**: the syntax review of the design branch, round on concurrency.

### §1134 — The low-level surface stops at `ptr<T>`: no layout annotation, no alignment annotation, no masked value type 🟢

REPRO: `@repr(C)`, `@align(64)` and `Mask<V>` appear nowhere under `docs/`, and `sizeof<T>()` of a type with no promised layout is refused (`tests/samples/compile_fail/structs/sizeof_unpromised_layout.axle`). A program that writes into a buffer at computed offsets can promise a layout only through `extern "C"` and `@layout(packed)`.

**Needs explicit user approval before any work: new annotations and a new type.** Settle first whether `ptr<T>` plus `@layout(…)` is enough.

**Guard**: a `compile_pass` sample that promises a layout and reads `sizeof<T>()` of it, once the form is chosen; a `compile_fail` sample for the refusal today.

**Where**: `crates/0-base/axle_ast/src/declaration/annotation.rs` (the name table), the annotation registry in `crates/2-sema/axle_sema_kernel/src/annotation/`, `docs/internal/language/interop-and-crates.md`.

**Size**: M

**Source**: the syntax review of the design branch, round on the low-level surface.

## Requested by `cubecore`

### §1154 — No float mode for a whole package: `strict` is written function by function 🟠

A program whose output must be bit-identical to a reference (a world generator checked against another implementation, a lockstep simulation, a replay) needs every float operation strict. The only spelling is `@float(strict)` on each function, and the default is `contract`: one forgotten function is silent, and shows only on a target that fuses.

**Repro**: `[profile.release]` with `float = "strict"` is refused by the manifest (`TOML parse error`, unknown field).

**Shape**: a package-level key whose value is one of the `@float` words, read as the default of every function of **that** package; an annotation on a function still wins. It belongs to the package and not to the final build: a strict library stays strict in a program that is not, and a dependency is not changed by its user.

**What blocks**: where the key lives (`[package]` says it is a property of the code, `[profile.*]` that it is a build choice; the need above is the first), and what a generic or `@inline` body of a strict package becomes when it is instantiated elsewhere. `§1153` comes first: without it the default is lost at the first inlined call.
**Guard**: an IR test on a two-package project: no float operation of the strict package carries a flag, those of the other keep `contract`; a manifest test refuses an unknown word by naming the three accepted.
**Where**: `crates/6-tools/axle_project/src/manifest.rs` (`ProfileSection`, the package table), `crates/2-sema/axle_sema_lowering/src/hir_builder/function/declared.rs` (`fp_mode`, today `unwrap_or_default`).
**Size**: M
**Depends on**: `§1153`.
**Source**: requested by `cubecore` (a Minecraft server and client core), axle 0.25.0, 2026-12-22.

### §1155 — A panic in one task ends the whole process: nothing contains it 🟠

`panicMsg`, an out-of-bounds index, a division by zero and a narrowing that does not fit all leave through libc's `exit(1)`. A server that holds a hundred players in as many tasks loses all of them for one bad index in one task, and no `catch` sees it. A `throw` does cross `await`: the two failures of one program follow opposite rules.

**Repro**:

```axle
fn pick(xs : i32[], i : i32) : i32 { return xs[i]; }
fn main() : void {
    let xs = new i32[3];
    let t = spawn pick(xs, 7);
    try { let r = await t; println(r); } catch e : Exception { println("caught"); }
    println("still alive");
}
```

prints `axle: index 7 out of bounds for length 3` and exits 1; neither line of `main` runs.

**What is needed**: a boundary the program asks for. A panic inside a task started under it ends that task only, and its `await` raises a named exception. Outside the boundary the process still ends: that default is right and must not change.

**What blocks**: a design, to be approved before any work. (1) What the dead task owned: its arena can be freed whole, its heap objects and `Shared` counts need an unwinding path or an accepted, documented leak. (2) A lock it held protects a state nobody finished writing: poison it or refuse containment. (3) The trap is `noreturn nounwind` in codegen; a contained one needs either the exception path or a stack switch away from the task. (4) A native frame on the stack cannot be unwound.
**Guard**: the program above under the boundary prints `caught` and `still alive`; a twin where the task holds a lock shows the chosen lock rule; the same program without the boundary still exits 1.
**Where**: `crates/4-runtime/axle_runtime/src/exception/panic.rs`, `crates/4-runtime/axle_runtime/src/concurrency/coro/`.
**Size**: L
**Depends on**: `§1055` (containment of a Rust panic in a native), `§497` (the name of the hard abort), `§1004` (an index fails four ways).
**Source**: requested by `cubecore` (a Minecraft server and client core), axle 0.25.0, 2026-12-22.

### §1156 — `ServerSocket` listens on loopback only: no Axle program can serve another machine 🟠

`ServerSocket(port)` binds `127.0.0.1`, by a constant, and no overload takes an address. The comment gives the reason, and it holds: being reachable from the network is a decision a program states. The language gives no way to state it.

**Repro**: `new ServerSocket(25565)`, `bind()`, then a connection from another host is refused. `BIND_INTERFACE` is the only address in the bind path.

**Shape**: a second constructor that names the interface (an address to bind, IPv4 or IPv6, all interfaces included), the present one unchanged. The accepted `Socket` already reports its peer.

**What blocks**: nothing technical. Decide the spelling of "all interfaces", dual-stack behaviour on `::` (it differs between Windows and Linux) and whether address reuse is exposed.
**Guard**: a test that binds a named address and reads it back from the listener; the one-argument constructor still reports loopback. The check from a second machine is manual.
**Where**: `crates/5-stdlib/axle_stdlib/native/net/server_socket.rs` (`BIND_INTERFACE`), `crates/5-stdlib/axle_stdlib/axle/net/net.axle` (`class ServerSocket`).
**Size**: S
**Source**: requested by `cubecore` (a Minecraft server and client core), axle 0.25.0, 2026-12-22.

### §1157 — TLS is client-only: no server side, no client certificate, no private authority 🟠

The archive exports `connect`, `read`, `write`, `close` and `last_error`. A program cannot accept a TLS connection, present a certificate of its own, or trust an authority that is not in the default roots. An HTTPS endpoint, and mutual TLS between the nodes of a cluster, both need a foreign library today.

**What is needed**: a server configuration (certificate chain and private key), an accept over an accepted `Socket`, a client configuration that adds a private root and presents a certificate, and on the server the request for the peer's certificate and its verified identity.

**What blocks**: the surface, not the protocol: `rustls`, already linked, implements both sides. Decide how a private key enters the program and is erased, and fix the error channel first (`§414`: every failure is `-1` plus a text), since a server must tell a refused certificate from a closed socket.
**Guard**: a loopback pair in one process: a handshake that succeeds, one refused for an unknown authority, one refused for a missing client certificate, each with its own error. This is also the loopback TLS fixture `§1081` says is missing.
**Where**: `crates/5-stdlib/axle_tls/src/lib.rs`, `crates/5-stdlib/axle_stdlib/axle/net/tls.axle`.
**Size**: L
**Depends on**: `§414`; `§1156` for a server reachable from another machine.
**Source**: requested by `cubecore` (a Minecraft server and client core), axle 0.25.0, 2026-12-22.

### §1158 — No UDP socket 🟡

Nothing in the runtime, the reactor or the standard library opens a datagram socket. Game transports (RakNet), DNS written in Axle, discovery on a local network and QUIC are out of reach without FFI.

**What is needed**: bind to an address, send to an address, receive with the sender's address, in blocking and suspending forms, on buffers the caller owns. A datagram longer than the buffer must be reported, never silently cut.

**What blocks**: the reactor waits on streams and listeners; a datagram receive needs its own operation on each backend (IOCP and the unix ones). Do not add a separate public verb for the suspending form: a launched function waits through the verb's `__poll…` twin.
**Guard**: a loopback exchange that checks the sender's address, an empty datagram, and one longer than the buffer.
**Where**: `crates/5-stdlib/axle_stdlib/native/net/`, `crates/4-runtime/axle_reactor/src/`, `crates/5-stdlib/axle_stdlib/axle/net/net.axle`.
**Size**: M
**Source**: requested by `cubecore` (a Minecraft server and client core), axle 0.25.0, 2026-12-22.

### §1159 — `std/crypto` does not exist: no SHA, HMAC, AES, secure random or big integers 🟡

`§11.2` lists the module as not started, and `text/checksum.axle` sends the reader to it. The need, now concrete and in order of use:

1. **Secure random bytes.** The runtime already asks the system for a hash seed; no Axle function gives those bytes to a program, and `Random` is not made for secrets (`§1050`).
2. **SHA-1, SHA-256, SHA-512 and HMAC** in streaming form over bytes. SHA-1 for compatibility with existing protocols only, and its page says so, as `§X16` does for MD5.
3. **AES** (CFB8, CTR, GCM), with the processor's instructions when present and a constant-time form when not.
4. **Big integers** with modular exponentiation, for RSA. `§1039` sets its speed.
5. A **constant-time comparison** of two byte buffers.

**What blocks**: the split between Axle and the library `rustls` already links. Hashes and HMAC can be pure Axle; RSA and AES without instructions are where a hand-written version leaks through timing, and need a review before being called safe.
**Guard**: the published vectors (FIPS 180, RFC 4231, the AES vectors of NIST) per algorithm; for streaming, the same digest whatever the cutting of the input.
**Where**: a new module under `crates/5-stdlib/axle_stdlib/axle/`.
**Docs**: `docs/internal/stdlib/`.
**Size**: L (S for random bytes and the comparison, M for the hashes)
**Depends on**: `§1039` for big integers.
**Source**: requested by `cubecore` (a Minecraft server and client core), axle 0.25.0, 2026-12-22.

### §1162 — A top-level constant cannot be an array, nor two constant strings joined 🟡

`const TABLE : i32[] = [1, 2, 3];` and `const JOINED : string = "ab" + "cd";` are both refused with E0720, "must be initialised by a constant expression".

**Cost to a program**: a fixed table (the length and distance bases of deflate, the round constants of MD5 and SHA-256) becomes a class field filled in a constructor, so each decoder allocates and fills its own copy. A long text constant has to stay on one line.

**What is needed**: an array literal of constant elements accepted at top level and emitted as read-only data, shared by every thread; `+` between constant strings folded at compile time.

**What blocks**: writing through such a table must be refused at compile time, including through a parameter it is passed to.
**Guard**: a `compile_pass` sample reading a table from two threads, a `compile_fail` sample writing to one.
**Where**: `crates/2-sema/axle_sema_core/src/error/msg/globals.rs` holds the refusal.
**Size**: M
**Source**: requested by `cubecore` (a Minecraft server and client core), axle 0.25.0, 2026-12-22.

### §1196 — No carry-less multiply, and no way for a program to ask what the processor has 🟡

A program cannot reach `PCLMULQDQ`, the 64 by 64 bit multiply without carries, on any vector type. It cannot either ask at run time whether the processor has an instruction: the probe of `simd_dispatch/cpu_features.rs` serves the runtime's own kernels only.

**Cost to a program**: a CRC-32 (gzip, zip) stays on lookup tables. Measured in CubeCore on one buffer: 44.4 µs with slicing-by-8 tables, 1.4 µs for the JVM.

**What is needed**: a carry-less multiply on `u64x2` that names the half of each operand; a feature query answered once at startup, one name per feature (`pclmul`, not a level); and `§1043`, so that only the function behind the query is compiled with the feature.

**Compatibility — read before writing any of it**:
- **`PCLMULQDQ` is in no x86-64 level.** `x86-64-v2`, the default target, does not promise it: Nehalem Xeons (2009) are v2 machines without it, Westmere (2010) brought it, and a hypervisor may hide it. `CpuLevel::V2` or `V3` must never stand for it: it needs its own probe bit (`cpuid` leaf 1, ECX bit 1).
- **Running it where it is missing kills the process** (`#UD`). The default build must keep working on such a machine, so the table version always ships and the choice is made at run time. Raising the default target is not a fix.
- **The feature must stay out of the rest of the module.** Enabled for the whole module, it lets the back end use it outside the guarded function.
- **The SSE4.2 `crc32` instruction is not a substitute.** It is in v2, but it computes CRC-32C, another polynomial: gzip and zip would get wrong sums.
- **The wide forms are another feature.** `VPCLMULQDQ` on YMM or ZMM has its own `cpuid` bit and needs the operating system to save that state (`XCR0`).
- **Other targets**: on aarch64 `PMULL` is optional and needs its own query, and the optional `CRC32` instructions do use the gzip polynomial; wasm has neither, nor a run-time query. There the operation falls back to a software version with the same bits.

**What blocks**: `§1043`.
**Guard**: the operation against a bit-by-bit reference on random operands, with the instruction and with the fallback forced; a CRC-32 giving the same sums on both paths; an IR test that no function outside the guarded one carries `+pclmul`; a run under a processor model without it (Nehalem in an emulator).
**Where**: `crates/4-runtime/axle_runtime/src/simd_dispatch/cpu_features.rs`, `crates/0-base/axle_hir_core/src/vector/op.rs`, `docs/public/vectorisation/simd-cpu-dispatch.md`.
**Size**: L
**Depends on**: `§1043`.
**Source**: requested by `cubecore` (a Minecraft server and client core), axle 0.25.0, 2026-12-23.

### §1197 — `shuffle` takes only a constant mask: no byte permutation chosen at run time 🟡

`v.shuffle([…])` needs a literal mask and refuses a computed one with E0716. The advice in the docs, store the vector, reorder it in memory and reload it, gives up the vector.

**Cost to a program**: a 16-entry table cannot be looked up for 16 bytes at once. That lookup is the usual kernel for unpacking 4-bit palette indices, finding character classes in text and moving bytes by a computed order. The gain is not measured in CubeCore yet.

**What is needed**: a separate method on `u8x16`, such as `table.lookup(indices)`, so that the cost of a computed mask stays visible beside `shuffle`.

**Compatibility — the instruction is safe, its meaning is not the same everywhere**:
- **x86-64**: `PSHUFB` is SSSE3, which `x86-64-v2` includes, so the default target needs no run-time choice. A build lowered to the v1 baseline does not have it and needs a scalar version.
- **An index past 15 differs by target**: `PSHUFB` gives 0 only when bit 7 is set and otherwise keeps the low 4 bits, so 16 reads entry 0; aarch64 `TBL` and wasm `i8x16.swizzle` give 0 for every index past 15. The language must state one answer, and pay for the correction where the target disagrees.
- **32 bytes are not one table**: AVX2 `VPSHUFB` looks up inside each 128-bit half. A `u8x32` form must say so or be left out.

**Guard**: all 256 index values against the scalar loop, on x86-64 and aarch64; an IR test of one `pshufb` on the default target when the indices are proven below 16.
**Where**: `crates/0-base/axle_hir_core/src/vector/op.rs`, `crates/2-sema/axle_sema_lowering/src/hir_builder/expr/dispatch/calls/intrinsics/vector_builtins/`, `docs/public/vectorisation/simd.md`.
**Size**: M
**Source**: requested by `cubecore` (a Minecraft server and client core), axle 0.25.0, 2026-12-23.
