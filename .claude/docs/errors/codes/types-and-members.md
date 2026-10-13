# Types, members, and declarations

Type and shape mismatches, trait conformance, cross-crate visibility, import paths, class construction and member access, the inheritance graph, enum factories, and top-level constants.

## Type & shape (E0001-E0021)

| Code | Trigger |
|---|---|
| E0001 | Generic type / shape mismatch — used by 25+ named factories (`type_mismatch`, `var_decl_type_mismatch`, `argument_type_mismatch`, `invalid_cast`, non-bool condition, the enum diagnostics below, …) |
| E0002 | Undefined variable |
| E0003 | Duplicate declaration — the first declaration stays bound in the name table; the duplicate is reported and never written |
| E0004 | Cannot assign to immutable / `readonly` field write outside the constructor / a field read or written from outside the rung its marker admits (see [`sema/checks/visibility.md`](../../sema/checks/visibility.md)) |
| E0005 | Unhandled / undeclared exception |
| E0006 | Wrong number of arguments |
| E0008 | `break` outside a loop |
| E0009 | Missing return value (bare `return;` in a non-void function) |
| E0010 | Read of a local uninitialised on every path reaching the read (definite assignment) |
| E0011 | An `@<name>` on a declaration, a method, or a field is outside the closed vocabulary `hir_builder::annotation` maintains, or an axis annotation carries no value or one outside its closed set, or a field annotation names a field it does not have. The hint names the closest recognised name — or, for a value written as a name (`@fast`), the annotation that takes it. A name only the stdlib's vocabulary holds (`@wait`) is unknown by this same rule when a program writes it, and absent from its hint list. |
| E0012 | A known annotation on a site it does not concern — each spec in the table names its sites (`@layout` on a class or a struct, `@link` on a function, `@wait` on a stdlib native and never on a body, whose waits are read off the calls it makes, …). An `extern … from` block is a site of its own and admits `@target` alone: a binding annotation such as `@link` or `@wait` names one declaration, so on a block it is E0012 rather than a fact copied onto every member. Nothing reads it elsewhere, so it would compile as if absent. |
| E0013 | `continue` outside a loop |
| E0014 | Undefined type |
| E0015 | Method not found on type |
| E0016 | Field not found on type |
| E0017 | Undefined namespace |
| E0018 | Callee expression is not callable |
| E0019 | Division / modulo by a **literal-zero** divisor — integer `0` **and** float `0.0`, both caught at compile time. A float `_ / 0.0` is a compile error, not an IEEE ±Inf/NaN producer: codegen's float-div guard traps a runtime float-zero divisor, so the literal case is rejected for consistency with that trap. A non-literal zero divisor is not analysed statically; it traps at runtime through the same codegen guard (integer and float alike). `division_by_zero` in `error::msg::arith`. |
| E0021 | Unreachable code after a terminator |

**Retired in this range** : E0007 (a constructor helper no pass calls) and E0020 (an unminted gap, kept for symmetry with the E0021 unreachable diagnostic). E0010 is active — the definite-assignment rule (read of a possibly-uninitialised local) — and so are E0011 and E0012, the closed declaration-annotation vocabulary and the sites each annotation concerns.

Two more gates in this family carry the generic **E0001** code rather than a dedicated slot:

- **Division / modulo overflow** — a literal `INT_MIN / -1` (or `% -1`) for the promoted target type: the mathematical quotient (`INT_MAX + 1`) does not fit and LLVM `sdiv` / `srem` produce a poison value, so `division_overflow` (`error::msg::arith`) rejects it at sema.
- **Void-operand arithmetic** — a `void`-typed operand (typically a call to a no-return-type function) used in an arithmetic expression is reported non-numeric through `arithmetic_non_numeric`, mirroring the cast path's void-operand rejection (`cast_void_operand` / `cast_void_call_operand`).

## Abstract classes & methods (E0022-E0025) — **retired**

The `abstract` keyword was removed: with no virtual dispatch it only ever
expressed a compile-time obligation, which a `trait` (RTTI-backed
dispatch) covers strictly better. E0022-E0025 are retired and their slots
remain reserved. Required-method contracts go through traits
(E0026/E0029/E0030); a base class with a default body that subclasses
override is a plain `class`.

## Trait conformance (E0026, E0029-E0030)

Enforced by `hir_checks::trait_conformance` (the trait contract lowers to the shared `HirTypeDef::Trait` representation) — a class that names a trait in its `:` clause must satisfy the whole contract, and a trait-typed receiver only sees the contract.

| Code | Trigger |
|---|---|
| E0026 | A class declares `: T` but is missing one of `T`'s methods |
| E0029 | A class method's signature does not match the trait contract (parameter / return types differ) |
| E0030 | A method called through a trait-typed receiver is not in the trait's contract |

### E0771 — an `impl Self` table on a trait with other than one method

A trait's `impl Self { Type => body, … }` table is flat: a branch names a type and a
body, never a method. So it can answer for exactly one method — the single method of a
one-method trait — and `lower_decls` (`on_trait`), `preregister_ids` and `trait_def`
all gate on `methods.len() == 1`. On a trait declaring two methods, or none, nothing of
the table survives: no function slot is reserved, no body lowered, no entry in the
bound-satisfaction table, and the offer to box a value into the trait disappears. The
errors that follow (`E0601` at a bound site, `E0015` at a direct call) point at the
use, never at the declaration the reader wrote.

E0771 is raised in `on_trait`, once per trait, at the **first branch**, naming the trait
and its method count. The fix is to split the trait so the method the table answers is
alone in its own trait, or to implement the methods on a class declaring `: Trait`. Giving
a branch a method name would be a grammar change, not a diagnostic. Guards: the
`tests/samples/compile_fail/oop/impl_self_on_multi_method_trait_is_e0771.axle` sample and the
`crates/2-sema/axle_sema/src/tests/core/declarations.rs` unit tests (the one-method trait keeps its table). `E0768` stays
reserved; `E0771` took the next free slot after `E0770`.

### E0774 — an ambiguous constructor call

A class may declare several constructors, and `new C(args)` (or a subclass's
`super(args)`) selects one by **arity first, then argument type**: the candidates
whose parameter count equals the call's, then those whose every parameter accepts
the corresponding argument. An argument the compiler would **widen** is assignable
to every candidate that accepts the wider type, so `new C(n)` with `n : i32`
against `(i32)` and `(i64)` reaches both — the call names no single constructor,
and is refused rather than resolved by declaration order, which would run one the
source never selected.

The resolution lives in one place (`hir_builder::expr::mem::ctor_check`, read by
both the `new` site and `super`), and the chosen constructor is stamped on the
allocation node (`HirAllocation::ctor_fid`) so codegen calls it rather than
re-selecting by class. E0774 is raised there and names every candidate. Passing a
value that selects one candidate, or giving the constructors different arities,
resolves it. The wrong-argument-count case (no candidate takes that many
arguments) stays **E0006**. Guards: the
`tests/samples/compile_fail/classes/ambiguous_constructor_call.axle` sample and
the
`tests/samples/compile_pass/classes/multiple_constructors_resolve_by_arity.axle`
sample. `E0773` (a fixed-size field's non-constant `T[N](…)` fill) precedes it
and `E0774` is the next free slot after it.

## Cross-crate resolution (E0028, E0036)

Raised by name resolution (`error::msg::name`) when a `use <dep>::…` path reaches into a declared dependency.

| Code | Trigger |
|---|---|
| E0036 | The named item does not exist in the referenced dependency |
| E0028 | The item exists in the dependency but is not `pub` |

## Stdlib import paths (E0756)

A `use` path names a module, and is checked against it. For a `std`-rooted
path the symbol must be exported by the module the path names **exactly**, or
by any module **below** it — the pair is what makes a short spelling a feature
(`use std::ffi::libc::libc_malloc;` reaches `std/ffi/libc/mem`) and a wrong one an
error.

| Written | Verdict |
|---|---|
| `use std::ffi::libc::libc_malloc;` | resolves — the symbol is in a module below the group named |
| `use std::io::libc_malloc;` | **E0756** — the module exists, the symbol exists, but not under this path |
| `use std::totally::bogus::thing;` | **E0756** — nothing declares `thing` anywhere |

Two messages, because the two mistakes take different advice:

- **`import_not_under_path`** — the symbol exists elsewhere, so the hint names
  its real home. Re-checking the spelling would be wrong advice: the name was
  already right.
- **`import_names_nothing`** — nothing exports the name, so nothing can be
  suggested; the hint says it is a misspelling rather than a misplaced path.

Three things are deliberately **not** rejected here:

- **A non-`std` root.** Someone else's namespace is answered where it is
  understood — a dependency alias against that crate's export table
  (E0036 / E0028), a local module by the project resolver.
- **An empty metadata blob.** A bootstrap or a harness built without the
  library has no library for a symbol to be absent from, so refusing every
  import would answer a question nothing asked.
- **A class member imported as a free function** (`use std::collections::add;`).
  The module is right and the name is right; the mistake is at the call site,
  and **E0002** (`imported_name_is_method`) words it better — it names the
  owning class and shows the `list.add(x)` form.

The rule itself is `StdlibMetadata::resolve_import`, asked by
`register_refusals::stdlib_path_holds`; see
[`../../sema/pipeline/pre-passes.md`](../../sema/pipeline/pre-passes.md).
Samples: `tests/samples/compile_fail/import_errors/`.

## Signed / unsigned mixing (E0037)

| Code | Trigger |
|---|---|
| E0037 | An arithmetic (`+ - * / %`), comparison (`== != < <= > >=`) or bitwise (`& \| ^`) operator whose two operands are integers of different signedness; also an implicit conversion across signedness at a `let`, an argument, or a return |

Both operands are well-typed and the *join* is what has no answer. `i32` and
`u32` have the same width, so nothing about the pair prefers either reading,
and whichever one a promotion picked would decide the result: read signed,
`-1 < 1` holds; read unsigned, `-1` is `4294967295` and it does not. C promotes
to unsigned and answers *false*. Axle asks instead, and the cast the user
writes is the answer.

The rule is one sentence — **implicit numeric widening never crosses
signedness** — and it holds in every context, including the value-preserving
ones like `u32 → i64`. A larger sound set was available and not taken: this can
be relaxed later without breaking a program, where tightening it later would.

Two exemptions, both because no join happens:

- **Shift counts.** `x << n` types as `x`, so `u32 << i32` is legal exactly as
  `i32 << i64` is.
- **Integer with float.** `u32 + f64` is `f64`, as `i32 + f64` is. The rule is
  about two integers.

A bare integer literal is not a mix: written against an unsigned operand it
takes that operand's type when the value fits, so `n != 4000000000` compares
two `u32`s. Only an operand with a type of its own can conflict.

Produced by `assignability::join_numeric`, whose `NumericJoin` verdict
separates "not numeric" from "signedness mismatch"; reported through
`binary::report_signedness_mix`, which names the signed side first whichever
order the operands were written in.

## Negating an unsigned integer (E0038)

| Code | Trigger |
|---|---|
| E0038 | Unary `-` whose operand is `u8` / `u16` / `u32` / `u64` |

Refused despite being well-defined. Axle's integer operations wrap, so `-a` on
a `u32` holding 5 is 4294967291 — an answer, arrived at from an expression that
reads as "minus five". Nothing downstream mentions the gap, so the only way to
notice is to already suspect it.

`~x` stays legal on unsigned and is the useful one (`~(0 as u64)` is
`u64::MAX`); `0 - x` stays legal too, because a subtraction from zero says out
loud that it is one.

## Shared allocation & construction (E0031, E0034, E0039)

| Code | Trigger |
|---|---|
| E0031 | `new shared T(…)` where `T` is a stdlib handle class (an `i64` registry handle, not a heap struct) — a refcounted `Shared<…>` header can't carry the handle, so methods read back a stale copy and abort cross-thread. Rejected in the `new` lowering (`expr::mem::allocation`); `Shared<UserClass>` stays valid. |
| E0039 | `Shared::wrap(x)` / `Shared::try_unwrap(s)` where the payload that crosses the boundary — `x`'s type, or the `T` of the `Shared<T>` handed to the recovery — has no class beneath its pointer wrappers. Both transitions move an object's **fields** behind a refcount header, copying `sizeof(T_static)` from the source block, so a primitive has neither fields to copy nor a size the allocator was told about. `Shared::wrap(malloc<T>(n))` is not this case: an array operand is the allocation itself, typed as the handle (`expr::dispatch::calls::shared_call::share_array_allocation`). Raised in `expr::dispatch::calls::shared_call::shared_transition_call`, alongside the handle-class refusal E0031. Hint: share a class instance (`Shared::wrap(new Foo(…))`, `Shared::try_unwrap` recovers one); a primitive is copied by assignment and needs no refcount. |
| E0034 | A plain `new T(…)` (an owned allocation with no `{strong, weak}` refcount header, typed `HeapOwned<T>`) is **assigned or returned into a `Shared<T>` slot**. The pointer-peeling assignability rules would otherwise wave the promotion through — a function's signature return type keeps a redundant owning layer (`Shared<T*>` = `HeapShared<HeapOwned<..>>`), so `return new T(…)` matches the `T → Shared<T>` widening arm — and at runtime the shared inc/dec/free would read the counts off unrelated memory and corrupt the heap (a segfault, not a diagnostic). Detected by `assignability::plain_new_into_shared` (a `HirExprKind::HeapAlloc` value into a `HeapShared` target) and rejected at the two construction sites: the return check (`hir_checks::return_type`) and the `let`-binding check (`hir_builder::stmt::var_decl`). Hint: construct it shared (`new shared T(…)`) or share an existing value (`Shared::wrap(…)`). The valid forms — `new shared T(…)` (`SharedAlloc`), `Shared::wrap(x)` (a `Call`), and aliasing / returning an existing `Shared<T>` (a `HeapShared` value) — are never `HeapAlloc`, so none is caught. |

## Member access & class construction (E0027, E0740, E0741, E0743–E0747, E0760, E0761)

Raised in `error::msg::oop` / `error::msg::access` / `error::msg::flow` when a class member is reached the wrong way or a class is constructed like a struct.

| Code | Trigger |
|---|---|
| E0027 | A static (class / utility) member is reached with `.` instead of `::` (`Foo.staticMethod()`) — `.` is the instance-member operator, statics use the `::` path. Hint rewrites it to `<Type>::<method>(...)`. |
| E0740 | A constructor may leave a non-nullable heap field unassigned on a path that completes construction — the field is zero-initialised to null and its teardown dereferences that null. Checked by `hir_checks/ctor_field_init/`, which asks `hir_checks::zero_init_owner` the question that actually matters: does leaving *this* field at zero hand the rest of the compiler a live pointer that is not there? An `i32` starting at 0 is harmless and a `Nullable<T>` starting null is what the language says; the diagnostic fires only where the zero word is read back as a pointer — the synthesised destructor frees it, an access dereferences it. Hint: assign the field on every branch, or declare it `T \| null`. The rule is per constructor, so it carries its own degenerate case: a class that declares **no** constructor assigns no field, and every such field of it is reported at its declaration — the line the author must change is the field, not a constructor that does not exist. A `struct` is exempt (built by a brace literal that names every field — that half is E0743), and so is a class synthesised from stdlib metadata, whose constructor lives in the stdlib build. |
| E0741 | `ClassName { field: … }` brace-initialisation applied to a `class` / `exception` — a class carries a runtime type tag and (for a subclass) an inherited layout that brace-init cannot populate. Hint: build it with `new ClassName(...)`; brace-init is only for plain `struct` value types. |
| E0743 | `Name { … }` omits one or more of the struct's fields. A brace literal is the whole value: codegen stores the slots the literal names and no others, so an omitted field keeps its zero-initialised bytes — `0` for a number, **null** for a `string`, an array, or an object reference, which is a non-nullable type holding null. The struct-literal half of the hazard E0740 names for a constructor. Raised by `hir_builder::expr::mem::struct_literal`, which tracks which SLOT each written name resolved to rather than counting names — a repeated name would otherwise make a literal look complete. Hint: supply every field, or declare the optional ones `T \| null`. |
| E0744 | `Name { f: a, f: b }` names the same field twice: both writes reach one slot, so one value is discarded and which one survives is decided by emission order, not by the source. Falls out of the same per-slot tracking as E0743, and the two are reported independently. Hint: keep the intended value and delete the other. |
| E0745 | An argument label that does not match the parameter it is written in front of: a different parameter of the same callee (a label annotates a position, it does not move the value — see `hir_builder::expr::dispatch::calls::named_args` for why reordering is refused rather than implemented), a name the callee has no parameter for, or a label at a call whose declared parameters are not reachable (a variadic builtin). That last shape is the general expression lowering refusing a `NamedArg` wrapper no call path consumed — a label is never silently dropped, since dropping one leaves a wrong label reading as correct. Hint: reorder the arguments, fix the name, or pass positionally. |
| E0760 | A `struct` field default the expression alone does not settle. The default is not evaluated at the declaration: it stands in for what the author would otherwise have typed inside the literal, so it is lowered at **each literal's site**, in that scope. A default reading a name therefore reads whatever that name means *there* — a module binding `g` in one function and a local `g` in another, with the declaration saying neither and nothing red. A default that calls runs once per construction and resolves its callee in the site's scope. Accepted: literals, operators over them, a `::` path (no local can shadow one), a literal of another struct built from those, and an array literal in either shape — `[e, …]` and `T[N](v)`. An array is settled by its spelling like any other literal, and a default is evaluated once per literal, so two values never share one buffer; the struct's synthesised destructor releases what each value holds. A **class** field is exempt: its default is lowered in the constructor, which is one place and one scope, so `px : i32[] = malloc<i32>(8)` stays legal there. Raised by `hir_builder::type_def::field_default`. |
| E0761 | `a == b` / `a != b` where an operand is an **aggregate**: a `struct`, a tuple, a fixed-size `T[N]`, a SIMD vector, or a `T \| null` over one compared against anything but the bare `null` literal. Equality lowers to a comparison of two *words* — a numeric compare on a scalar, a pointer identity on a class / exception / trait object, `__stringEquals` on a `string`, an enum's tag on an `enum` — and an aggregate is none of those. Nothing could derive one either: which fields make up a value's identity is a decision its author takes, not a property of the layout. Lowering accepts the pair, and correctly, because the two types *are* compatible; whether a lowering exists reads the operand's type **definition**, and during lowering a type declared further down the file is still a placeholder that answers "struct" for every kind — so asking there would refuse `b == Button::Right` for an `enum` declared below its use. The question is therefore asked once the type table is complete, by `hir_checks::aggregate_equality`. Fix: compare the parts that make up the identity, or declare the type a `class` and `@derive(Eq)` for an `equals` method. `x == null` on a nullable aggregate stays legal — it is a present-flag test and never looks at the payload. |
| E0746 | retired — was: a class field declaring a default. A class field's `= expr` is prepended to every constructor body, so it has a construction site to run at |
| E0747 | `Name { … , ..base }` where `base` is not a `Name`. The spread reads each unsupplied field out of the base **by slot**, so a base of another type reads whatever sits at that offset — or past the end of a smaller one, an out-of-bounds field read with nothing to notice it by. Refused rather than coerced: two structs' slots have no correspondence. The fields the base would have supplied then report as omitted (E0743), which is true of the program as written. Hint: spread a value of the same struct. |
| E0775 | A `print` / `println` / `eprint` / `eprintln` argument whose type has no rendering. See [E0775](#e0775--print-of-a-type-with-no-rendering). |
| E0776 | A struct pattern with fields in front of a value-type `struct` scrutinee. See [E0776](#e0776--struct-pattern-on-a-value). |

## Inheritance graph (E0001 subclasses-Exception, E0032 cycle, E0033 multiple bases, E0040–E0041 `super`)

Enforced by `hir_builder::passes::check_inheritance`, which runs once every
class id is registered (after `preregister_field_layouts`) so it sees the
**complete** base chain regardless of source declaration order. The two
`super(...)` rows below are raised later, at the `super(...)` statement itself
(`hir_builder::stmt::super_call::super_call`), where the chain is walked for the
constructor the call reaches.

| Code | Trigger |
|---|---|
| E0001 | A user `class` subclasses `Exception` (or transitively reaches it) — declare an exception type with `exception X { … }` instead. Order-independent: `class A : B` / `class B : Exception` is rejected whichever is declared first. The `exception` declaration and stdlib modules are exempt. |
| E0032 | An inheritance cycle — a class's base chain reaches itself (`class A : B` / `class B : A`, or `class A : A`). Each class that is genuinely part of the cycle is reported; a class merely descending into a cycle is not, so the error count is the cycle size, not multiplied by its tails. |
| E0033 | More than one **base class** in a `:` supertype list — `class C : A, B` where both `A` and `B` are classes. Axle is single-inheritance; the `:` list may name at most one base class (plus any number of traits). Sema classifies each supertype via the `name → DeclarationKind` registry and rejects a second class. |
| E0040 | `super(...)` in a class that declares no base class — the call names the class above this one, and there is none. Reported at the `super(...)` span. |
| E0041 | `super(...)` where no class from the base up the chain declares a constructor. Only a constructor **written** on a class is reachable: the compiler synthesises none, and a class with no constructor is built by `new` without a call. Reported at the `super(...)` span, which a codegen-side report could name with neither the base nor the call. |
| E0777 | A derived constructor may complete without reaching any `super(...)`, and the constructor set `super(…)` resolves against — the nearest ancestor that declares constructors — has no zero-argument entry. The object is allocated zeroed and the inherited fields are written by the base's constructor, so a completing path that never runs one leaves that half at zero and every inherited field reads as `0` / `null` — silently, which is the defect. Raised by `hir_checks::ctor_field_init`, over the same forward dataflow as E0740: the inherited fields count as written when the constructor stores each one itself (the shape a synthesised stdlib constructor takes), and the required set is empty when some constructor on the chain takes no argument. Report is per constructor, not per field. Hint: call `super(…)` on every path that completes. |
| E0778 | A second top-level `extern "C" fn` binding one uncatalogued C symbol. See [E0778](#e0778--one-c-symbol-one-binding). |

## Detail — E0775, E0776, E0778

### E0775 — `print` of a type with no rendering

- **Trigger:** a `print` / `println` / `eprint` / `eprintln` argument that is a
  value-type `struct` / `enum`, a fixed-size `T[N]`, a tuple, a `Future<T>`, a
  range or a function.
- **Not triggered:** a class instance (prints as its address); a generic `T`
  (answers "renderable" — the monomorphised instance carries the concrete type).
- **Why:** every argument reaches the typed `axle_printf_*` family, which knows
  the scalar and pointer shapes only. Without the rule codegen stops with an
  internal error naming a `HirType`.
- **Single source:** `HirType::renders_in_print` carries the set and mirrors the
  codegen lowering (`hir_codegen/builtins/print.rs`).
- **Raised by:** `hir_checks::types::print_args` — a late check, because refusing
  during lowering would abort before the checks that report the real fault (a
  `for … of` over an integer, whose untyped binding was what reached the print).
- **Hint:** print the fields, or print the result of a `toString()` method you
  define.

### E0776 — struct pattern on a value

- **Trigger:** `Name { field, … }` in front of a value-type `struct` scrutinee.
- **Not triggered:** a `class` / `exception` scrutinee, including one behind
  `T | null` (which is the pointer itself); an empty field list (`Vec2 {}`),
  which reads nothing.
- **Why:** each listed field is read through the scrutinee's address, and a
  `struct` value is the aggregate itself.
- **Hint:** read the fields directly.

### E0778 — one C symbol, one binding

- **Trigger:** a second top-level `extern "C" fn` binding the same
  **uncatalogued** C symbol, through `@link(symbol = …)` or its own name.
  Raised on the second declaration, which carries a label on the first.
- **Not triggered:** a symbol with a row in `abi::runtime_fn` (declared once
  from its row; `E0764` judges a divergence); the stdlib build, whose overloads
  share a mangled stem by construction; two declarations of the same name
  (`E0003`).
- **Why:** codegen shares one declaration between bindings that marshal alike
  and leaves a differing twin under a suffixed name (`@strlen.1`) that no object
  provides. Pass 1 cannot tell which pairs marshal alike, so the rule refuses
  every second binding.
- **Scope:** one crate's declarations per run.
- **Raised by:** `hir_builder::passes::native_symbol_collision`.

## Enums (E0001 factories)

Enum declaration, construction and pattern diagnostics share the generic
`E0001` code (named `SemanticError` factories in `error::msg::flow`). They
fire in `hir_builder::type_def::enum_` (declaration), the variant-ctor
lowering (`expr::dispatch::calls::path::free_function`), and pattern lowering /
exhaustiveness (`expr::ctrl::match_expr`).

| Factory | Trigger |
|---|---|
| `enum_backing_not_integer` | `enum E : T` where `T` is not a signed integer |
| `enum_discriminant_not_const` | a `= …` discriminant that isn't a constant integer fold |
| `enum_discriminant_out_of_range` | a discriminant that doesn't fit the backing type |
| `duplicate_enum_discriminant` | two variants resolve to the same tag |
| `enum_payload_unsupported` | a payload field other than a scalar or `string` (owning objects / arrays) |
| `enum_ctor_arity` / `enum_ctor_arg_type` | wrong payload arg count / type at `E::V(…)` |
| `variant_pattern_on_non_enum` | an `E::V` pattern against a non-enum scrutinee |
| `unknown_enum_variant` | a variant name the enum doesn't declare |
| `variant_pattern_arity` | a variant pattern binding the wrong field count |
| `match_not_exhaustive_enum` | a `match` missing variants (names the gap) |

## Top-level constants (E0720)

| Code | Trigger |
|---|---|
| E0720 | A top-level global (`const` / `let`) has no initialiser, or its initialiser is not a constant expression (a literal, optionally negated). A type clash between the annotation and the constant is **E0001**. |

## See also

- [`../catalogue.md`](../catalogue.md) — the master index of every code
- [`ownership-and-bounds.md`](ownership-and-bounds.md) — Ownership, bounds, and iteration
- [`unimplemented.md`](unimplemented.md) — Unimplemented language features and the unsafe gate
- [`closures-and-arrays.md`](closures-and-arrays.md) — Closures, array spread, and join
- [`concurrency.md`](concurrency.md) — Concurrency — dispatch, verbs, and async gates
- [`simd.md`](simd.md) — SIMD — vector method dispatch and loop hints
- [`internal-and-codegen.md`](internal-and-codegen.md) — Internal invariants and codegen errors
