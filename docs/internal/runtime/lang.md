# `runtime/lang` — root types

**What this page covers.** The two circuits, what is wired and enforced between
them, each root declaration, the failure-branch roots and the five derivable
contract traits.

**What.** The root types of the language: `Object`, the root of every reference
type; `Exception`, the root of every throwable; `Closeable`, the marker for
releasable resources; and the failure-branch roots and derivable contract traits
built on them.

**Why.** Errors, resources and equality need one agreed root each, so the compiler
can check a `catch`, a `try` resource or a `@derive` without special cases per
class.

**How.** The roots are declared in `crates/4-runtime/axle_runtime/axle/lang.axle`,
and the failure subclasses that extend them live in
`crates/5-stdlib/axle_stdlib/axle/lang/lang.axle`.
The compiler reads the roots by name, so a rename has to move the reserved
constants too.

| Question | Where |
|---|---|
| Circuit separation, message slot | `crates/2-sema/axle_sema_passes/src/hir_checks/exceptions/type_circuit.rs` |
| Subclass catch closure | `hir_analyses::subclass_closure`, read by `HirProgram::catch_closure` |
| Derive synthesis | `crates/1-frontend/axle_parser/src/declarations/derive/` (`DERIVABLES`) |
| `Closeable` check | [`../sema/checks/closeable.md`](../sema/checks/closeable.md) |

**Auto-imported**: yes. `Object` and `Exception` are rows of
`crates/5-stdlib/axle_stdlib/axle/prelude.toml` `[types]`, and the derivable
traits resolve by lazy synthesis at first reference. User code names these roots
in `!` effect annotations and `catch`, and declares its own
`exception MyError { … }`, without a `use`.

## Two circuits

A throwable and a class are two different kinds of type. Each circuit has its
own root, and no `base` edge crosses between them.

```text
throwable circuit                     class circuit
-----------------                     -------------
Exception                             Object
├── RuntimeException                  └── (user classes)
│   └── IllegalStateException
└── IOException
    └── FileNotFoundException         Closeable   (trait, outside both)
```

## Inheritance status

| Aspect | State | What it means |
|---|---|---|
| Field inheritance | **wired** | A subclass inherits its base's fields and prepends them to its own. Re-declared names dedupe, and the own field shadows the inherited one. Every exception inherits `message` from `Exception`, and a subclass that also declares a `line` field ends up with `[message, line]`. `self.message` and `e.message` resolve on any subclass. |
| Circuit separation | **enforced** | A `base` edge never crosses between `HirTypeDef::Class` and `HirTypeDef::Exception`, in either direction (`hir_checks::exceptions::type_circuit`, E0001). The two lay their `__type_id` tag in different slots, so a crossed edge would have the same object's fields addressed one slot apart by its own methods and its base's. The check reads the stamped variant, so it sees a base synthesised from `stdlib_meta.bin` exactly as it sees a local one. |
| Message slot | **enforced** | An exception's physical field 0 is a `string` (`type_circuit`, E0001; factory `exception_message_slot`). The throw path reads it as the message and `free_exception` releases it as a string buffer. So `exception E { code : i32; message : string; }`, which puts the integer in that slot, is refused; declare `message` first or inherit it. |
| Constructor inheritance | **not wired** | A subclass needing a ctor declares one. It forwards the message to the base with `super(message)` as the first statement, then sets its own fields. A ctor never assigns `self.message` directly. |
| Subclass `catch` dispatch | **wired** | `catch e : Expected` matches `Expected` plus every exception whose base chain reaches it. Sema's `hir_analyses::subclass_closure` pass stamps `HirProgram::subclass_closure` (exception-only). Codegen reads it through the `HirProgram::catch_closure(expected) -> Vec<TypeId>` query, called from `axle_codegen_lowering/src/read/class/hierarchy.rs`. The chain of `i32` compares is built in `axle_codegen_lowering/src/exceptions/dispatch.rs`, so `catch e : Exception` covers every subclass. |

Subclass catch dispatch is a precomputed subclass-id closure, not LLVM-native EH (`invoke` / `landingpad`), which remains unused.

## Definitions

### `class Object`

Root of every reference type. The `handle : i32` field is the layout marker codegen reads to lay out a real type slot; the slot value itself is unused. `Object` is a plain class and sits **outside** the throwable circuit: it is not catchable and nothing throwable descends from it.

### `exception Exception`

The root of the throwable circuit, and the only declaration in the language that derives nothing — an `exception` with no `extends` clause derives `Exception`, which this one cannot do without deriving itself. The parser skips the injection for exactly that self-reference (`declarations/structs/exception.rs`), which is what `HirTypeDef::Exception { base: None }` models.

Field: `message : string`. Methods: `Exception(m : string)`, `getMessage() : string`.

Every throwable descends from here, so `catch e : Exception` is the catch-all and the LUB of any multi-catch union. An exception that needs an integer code declares its own `code` field — a code is not a base concept.

`message` is physical field 0 and must stay there: `EXCEPTION_MESSAGE_FIELD_INDEX` is `0`, codegen's throw path loads it with a bare load (no GEP), and the Rust `ExceptionPayload` (`src/exception/payload.rs`) mirrors the layout with `offset_of!` asserts.

The `exception` keyword is what keeps the `__type_id` tag in the *trailing* slot; a class carries a leading tag that would shift `message` by one.

### `trait Closeable`

Marker for resources that own a releasable handle (file descriptor, socket, mutex guard, …). Implementations promise that `close()` releases the resource and is idempotent.

The promise is only keepable because a handle class has a **second**, separate release. Its instance *is* the address of a Rust `Box`, so handing the registry slot back reconstructs that box. That is the one operation in the surface that must happen exactly once, and the exact opposite of what this contract promises about `close()`.

The two therefore have different names and different owners:

| Release | Gives back | Called by |
|---|---|---|
| `close()` | the resource | a program, as often as it likes |
| `__release` ([`naming::HANDLE_RELEASE_METHOD`](/crates/0-base/axle_hir_core/src/naming/handles.rs)) | the registration | no source; stamped once on the sole owner by `drop_insertion` |

Collapsing them is what made a double `close()` heap corruption: the call the contract invited was the call that freed the box.

Guard: `tools/watchdogs/check_handle_release_is_compiler_owned.sh` holds them apart in both directions.

Used by `try (r : T = init; …) { … }`: the lowering desugars the statement to `{ let r = init; defer r.close(); … body }`, so every declarer is a valid try-resource binding that auto-closes on scope exit.

Method: `close() : void ! IOException` (the `!` effect annotation marks `close()` as able to throw `IOException`).

Direct declarers: `File`, `BufferedReader`, `BufferedWriter`, `PrintWriter`, `Scanner`, `Socket`, `ServerSocket`, `SocketInputStream`, `SocketOutputStream`, `Process`, `Pattern`. Three traits lift the contract to a whole family:

| Trait | Declarers |
|---|---|
| `InputStream : Closeable` | `FileInputStream`, `ByteArrayInputStream` |
| `OutputStream : Closeable` | `FileOutputStream`, `ByteArrayOutputStream` |
| `Channel : Closeable` | `UnboundedChannel`, `BoundedChannel` |

Both names are **reserved by the language**: `closeable_check` (E0511) holds them as `axle_hir_core::naming::{CLOSEABLE_TRAIT_NAME, CLOSEABLE_RELEASE_METHOD}` and resolves the trait by name rather than being told which trait plays the part.

A rename here that kept every `.axle` source consistent would leave that check finding nothing, in silence.

Guard: `the_reserved_closeable_contract_is_declared_as_written` (`crates/5-stdlib/axle_stdlib/tests/ffi_symbols.rs`) pins this declaration against the two constants. See [`../sema/checks/closeable.md`](../sema/checks/closeable.md).

### The failure-branch roots

`axle_stdlib/axle/lang/lang.axle` declares the roots a recoverable failure hangs off — `IOException`, `InterruptedException`, `TimeoutException`, `ParseException` — and a subclass is covered through the same `base` chain that already carries catch coverage, so `catch e : IOException` catches `FileNotFoundException` without either of them restating anything.

None of them is marked, and none can be: there is one error model and no exemption from it, so a root has no property to declare that would change what a thrower owes. Every throwable is declared in the enclosing `!` set or caught, in the standard library as in user code. Enforcement: [`../sema/checks/exception-and-return.md`](../sema/checks/exception-and-return.md).

### Derivable contract traits

Five root traits are the contracts the `@derive(...)` annotation of a class,
struct or enum synthesises against (an exception refuses it). Deriving one both injects the method body
(field-by-field, in the parser's `declarations/derive/*`) and adds the
trait to the class's `:` supertype list (`implement_trait`), so the class
becomes a genuine subtype the trait vtable can dispatch. The trait names
resolve by lazy synthesis at first reference (like the exception roots),
so `@derive` and an explicit `: Eq` clause need no `use`.

| Trait | Contract method | `@derive` synthesis |
|---|---|---|
| `Eq` | `equals(self, other : Eq) : bool` | field-by-field `==`, ANDed (`true` for a field-less class) |
| `Ord` | `compareTo(self, other : Ord) : i32` | `-1`/`0`/`1`, declaration-order compare; first differing field decides |
| `Hashable` | `hashCode(self) : i64` | polynomial fold `acc = acc * 31 + (field as i64)` from a seed of `17` |
| `ToString` | `toString(self) : string` | `Class(<f1>, <f2>, …)` rendering (each field via `*ToString` coercion) |
| `Clone` | `clone(self) : Clone` | shallow copy `new Class(self.f1, …)` through the positional constructor |

The derivable set is the registry in
`crates/1-frontend/axle_parser/src/declarations/derive/mod.rs` (`DERIVABLES`).
Extending it is one row plus its synthesiser file.

- A hand-written method of the same name is a derive/manual collision (parse error).
- `@derive` on a generic class is rejected.
- The formatter re-emits an `@derive` class verbatim from source, so it never prints the synthesised methods. See the verbatim re-emission section of [`../fmt/README.md`](../fmt/README.md).

## See also

- [`console.md`](console.md) — `Console` typed stdio
- [`../stdlib/lang.md`](../stdlib/lang.md) — the exception cascade extending these roots
- [`../sema/checks/exception-and-return.md`](../sema/checks/exception-and-return.md) — checked-exception enforcement
- [`migration-to-axle.md`](migration-to-axle.md) — what else of the runtime could live on the `.axle` side.

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| Constructor inheritance | Not wired. A subclass declares its own constructor and forwards the message with `super(message)`. | A synthesised constructor that forwards the base's parameters, in the sema constructor lowering. |
| LLVM-native exception handling (`invoke` / `landingpad`) | Not used. Catch matching is the precomputed id closure and a chain of compares, not the unwinder. | The failure transport in [`../errors/failure-transport.md`](../errors/failure-transport.md) describes the planned carriers. |
