# Types, members, and declarations

Type and shape mismatches, trait conformance, cross-crate visibility, import
paths, class construction and member access, the inheritance graph, enum
factories, and top-level constants.

Every code on this page refuses a program whose meaning the compiler would
otherwise have to guess: a value read at the wrong offset, a method dispatched to
nothing, an import that names the wrong module, a field that starts out as a
null pointer. Sema refuses the source and names the mistake, so the fix is an
edit to the source and never a change the emitted code has to absorb.

The codes group by the mistake a user makes:

| Mistake | Codes | Sections |
|---|---|---|
| Mixing types | E0001, E0019, E0037, E0038, E0815 to E0819 | [type and shape](#type--shape-e0001-e0021), [signed mixing](#signed--unsigned-mixing-e0037), [conversions](#written-numeric-conversions-e0815e0819) |
| Naming something that is not there | E0002, E0014 to E0018, E0028, E0036, E0756 | [cross-crate](#cross-crate-resolution-e0028-e0036), [stdlib imports](#stdlib-import-paths-e0756) |
| Constructing, reading or printing a value wrongly | E0027, E0740, E0741, E0743 to E0747, E0760, E0761, E0774 to E0776 | [members and construction](#member-access--class-construction-e0027-e0740-e0741-e0743e0747-e0760-e0761) |
| Breaking a trait or inheritance contract | E0026, E0029 to E0033, E0040, E0041, E0777, E0779 to E0786 | [traits](#trait-conformance-e0026-e0029-e0030), [inheritance](#inheritance-graph-e0001-subclasses-exception-e0032-cycle-e0033-multiple-bases-e0040e0041-super) |
| Sharing an object wrongly | E0031, E0034, E0039, E0789 | [shared allocation](#shared-allocation--construction-e0031-e0034-e0039-e0789) |
| Declaring what the compiler does not read | E0003, E0004, E0011, E0012, E0720, E0775, E0778 | [type and shape](#type--shape-e0001-e0021), [constants](#top-level-constants-e0720) |

## Type & shape (E0001-E0021)

The generic code **E0001** is carried by more than a hundred named factories,
each with its own message. The other codes in this range name one mistake
each. A minimal trigger for the common cases:

```axle
fn main() : i32 {
    let total : i32 = 5;
    return total + missing;     // E0002: Undefined variable: missing
}
```

| Code | Meaning | Emitted by |
|---|---|---|
| E0001 | A type, shape or annotation does not fit its site; the generic code of the factories listed below | `error::msg::{types, arith, flow, access, exception, annotation}` |
| E0002 | A value-position name resolves to no binding, or a class member is imported as a free function | `error::msg::name` (`undefined_variable`, `imported_name_is_method`) |
| E0003 | A top-level name is declared twice, or a global collides with a function; a local takes the name of a parameter of its function; a subclass declares a field of its base again with another type | `error::msg::name` (`duplicate_declaration`, `local_reuses_parameter_name`, `inherited_field_changes_type`), raised by `is_name_taken` and `LowerCtx::refuse_parameter_name` |
| E0004 | An assignment or call that the declared assignability or visibility refuses: re-binding a `let` or a parameter (a `mut` struct parameter is stored whole, not re-bound), writing part of a value (struct, tuple, `T[N]`) a `let` keeps, a `readonly` field written outside its constructor, a member the rung hides | `error::msg::name`, `error::msg::access`, `hir_builder/expr/access_grp/lvalue.rs` |
| E0005 | A call, throw or handle consumption raises an exception that is neither caught nor declared in the `!` set, or a launch handle dies unconsumed while its task declares one (`handle_exception_abandoned`) | `error::msg::exception` |
| E0006 | Call site with the wrong number of arguments | `error::msg::access` (`wrong_argument_count`) |
| E0008 | `break` with no enclosing loop; a `break` in a loop's own test, update or `for` init counts against the loop around it | `hir_checks/flow/break_continue.rs` |
| E0009 | Bare `return;` in a function with a non-unit return type | `hir_checks/flow/bare_return.rs` |
| E0010 | A local declared without an initialiser is read on a path where it was never assigned | `hir_checks/flow/definite_assignment/` |
| E0011 | An `@name` outside the closed annotation vocabulary, or an axis annotation with a missing or unknown word | `hir_builder/pre_passes/annotation_check.rs`, `error::msg::annotation` |
| E0012 | A recognised annotation on a site it does not concern | `error::msg::annotation` (`misplaced_annotation`) |
| E0013 | `continue` with no enclosing loop (the same scope rule as E0008) | `hir_checks/flow/break_continue.rs` |
| E0014 | A type name that is not registered | `hir_builder/ctx/diagnostics.rs` (`lookup_type_or_err`) |
| E0015 | A method call on a type that declares no such method | `error::msg::access` (`method_not_found`) |
| E0016 | A field read or write on a type that declares no such field | `hir_builder/expr/access_grp/access.rs` (`resolve_field_or_error`) |
| E0017 | A `Namespace::name` path whose namespace resolves to nothing | `hir_builder/expr/leaves/scoped_path.rs` |
| E0018 | A call whose callee is an expression that is not a function, method or builtin | `error::msg::access` (`callee_not_callable`) |
| E0019 | Integer division or modulo by a literal zero; a float divisor never raises it (IEEE-754) | `hir_builder/expr/binary/arith.rs`, `hir_builder/expr/assignment/compound.rs` (through `arith::reject_zero_divisor`), `error::msg::arith` |
| E0021 | A statement after an unconditional `return`, `throw`, `break` or `continue` on the same path | `hir_builder/stmt/block.rs` (during lowering, not in `hir_checks/flow/`) |

**E0001**

- Message: factory-specific, e.g. ``This initializer is `{initializer}`, but the variable is declared `{declared}` ``
- Samples: `arrays/dynamic_buffer_into_a_static_field.axle`

**E0002**

- Message: `` Undefined variable: `{name}` ``; `` Undefined function: `{name}` ``; the help offers the near name
- Samples: unit test `test_call_undefined_function_reports_e0002` in `hir_builder/expr/dispatch/calls/path/free_function.rs`

**E0003**

- Message: `` `{name}` is declared twice ``; `` `{name}` is a parameter of this function, and a local cannot take its name ``; `` `{base}` already declares `{name}`, as a `{expected}`, and this declares it as a `{found}` ``
- Samples:
  - `duplicate_declaration.axle`
  - `variables/local_takes_a_parameter_name.axle`
  - `classes/redeclared_field_with_another_type.axle`

**E0004**

- Message: `Cannot assign to immutable variable `{name}``; `Cannot reassign the parameter `{name}``; `` `{name}` is a `let` holding a value, and this write changes it ``; `Cannot assign to readonly field `{field}` of `{class}` outside its constructor`; `Cannot access field ...`; `Cannot call ...`
- Samples:
  - `variables/let_is_not_reassigned.axle`
  - `variables/parameter_is_not_reassigned.axle`
  - `variables/mut_parameter_is_not_reassigned.axle`
  - `variables/let_struct_field_is_not_written.axle`
  - `variables/let_struct_mut_self_is_not_called.axle`
  - `variables/let_fixed_array_element_is_not_written.axle`
  - `classes/readonly_write_outside_ctor.axle`
  - `classes/method_not_visible_from_main.axle`

**E0005**

- Message: `call to `{callee}` may raise `{exception}`, which this function neither catches nor declares`
- Samples: `exceptions/finally_throws_unhandled.axle`

**E0006**

- Message: `` `{callee}` takes {expected}, but this call passes {found} ``, the receiver not counted; the help shows the declaration. A builtin or a function value has none to show: `This call needs {expected}, but passes {found}`
- Samples: `constructor_wrong_arity.axle`

**E0008**

- Message: `` `break` is used outside a loop ``
- Samples: `break_outside_loop.axle`

**E0009**

- Message: `` `return;` gives no value, but this function declares a return type ``
- Samples: `functions/bare_return_in_typed_fn.axle`

**E0010**

- Message: `` `{name}` is read before it is assigned a value on every path ``
- Samples:
  - `s08_use_before_init.axle`
  - `flow/match_arm_leaves_local_unassigned.axle`

**E0011**

- Message: `` `@{name}` is not a recognised annotation `` (hint names the closest known one)
- Samples: `annotations/inline_unknown_word.axle`

**E0012**

- Message: `` `@{annotation}` does not apply to {site} ``
- Samples: `annotations/inline_on_a_struct.axle`

**E0013**

- Message: `` `continue` is used outside a loop ``
- Samples: `continue_outside_loop.axle`

**E0014**

- Message: ``Unknown type `{type_name}` ``
- Samples: `classes/new_unknown_class.axle`

**E0015**

- Message: `` `{type}` has no method `{method}` ``, with the near name or the methods that can be called from here; `` `{field}` is a field of `{owner}`, not a method ``; `` `{method}` cannot be called on a value of type `{param}`, a type parameter ``
- Samples: `classes/edge_call_undefined_method.axle`

**E0016**

- Message: `` `{type}` has no field `{field}` ``, with the near name or the fields; `` `{method}` is a method of `{owner}`, not a field ``; `` `{ty}` has no fields, so `.{field}` does not exist ``
- Samples: `classes/edge_read_undefined_field.axle`

**E0017**

- Message: `` No type or module named `{ns}` is in scope ``
- Samples: `undefined_namespace.axle`

**E0018**

- Message: `This expression is not callable: only functions, methods and builtins can be called`; `` `{name}` has type `{ty}`, which is not a function ``; `` `{name}` is a class, and an object is created with `new` ``; `` `{name}` is a struct, and a struct is built with braces ``
- Samples: `functions/call_non_callable.axle`

**E0019**

- Message: `Division or modulo by zero`
- Samples:
  - `division_by_zero.axle`
  - `functions/int_divide_assign_by_zero.axle`

**E0021**

- Message: ``This statement can never run: it follows a `return`, `throw`, `break` or `continue` ``
- Samples: `functions/unreachable_after_return.axle`

### Factories that carry E0001

Three families share the generic code. A reader meeting E0001 looks at the
message, which names the factory's mistake.

- **Operators and conversions** — `arithmetic_non_numeric`, `bitwise_non_integer`,
  `shift_count_too_wide`, `logic_non_bool`, `cast_void_operand` (`error::msg::arith`,
  `error::msg::types`). A `void` operand, typically a call to a function with no
  return type, reports as non-numeric.
- **Division overflow** — a literal `INT_MIN / -1` (or `% -1`) for the promoted
  type. The quotient does not fit and LLVM `sdiv` / `srem` yield poison, so
  `division_overflow` rejects it at sema.
- **Annotation arguments** — `annotation_takes_no_arguments`: a marker annotation
  written with arguments.

Enum declaration, construction and pattern diagnostics are listed in the
[Enums](#enums-e0001-factories) section below.

## Abstract classes & methods (E0022-E0025) — **retired**

The `abstract` keyword is not part of the language: with no virtual dispatch, a
`trait` (RTTI-backed dispatch) covers the compile-time obligation. Required-method contracts go through traits
(E0026, E0029, E0030); a base class with a default body that subclasses
override is a plain `class`. The four codes have no emission site and are listed
under [Limits / Uncabled](#limits--uncabled).

## Trait conformance (E0026, E0029-E0030)

A class that names a trait in its `:` clause must satisfy the whole contract,
and a trait-typed receiver sees only the contract. The checks run in
`hir_checks/traits/trait_conformance.rs`, which reads the trait contract from the
shared `HirTypeDef::Trait` representation.

```axle
trait Reader {
    fn read(self) : i32;
}

class Mem : Reader {       // E0026: Mem does not provide `read`
    v : i32,
    Mem(v : i32) { self.v = v; }
}
```

| Code | Meaning | Message | Emitted by | Held by sample |
|---|---|---|---|---|
| E0026 | A class declares `: T` but lacks one of `T`'s methods | `` `{class}` declares the trait `{trait_name}` but has no method `{method}` `` | `hir_checks/traits/trait_conformance.rs` | `oop/trait_missing_method.axle` |
| E0026 | A class declares `: T`, omits a method `T` gives a default body, and no default was applied to it (the dispatch row would be short) | `{declarer}` declares the trait `{trait_name}` but has no method `{method}` | `error::msg::oop` (`trait_default_unavailable`) | covered by unit tests only |
| E0026 | The default body of a dependency crate's trait cannot be used in the implementing crate (it names something that crate would read differently, or the trait is generic) | `{declarer}` has no method `{method}`, and the default body of `{trait_name}` cannot be used here: {reason} | `error::msg::oop` (`trait_default_not_carried`) | covered by unit tests only |
| E0029 | A class method's signature differs from the contract, in a parameter or return type, or it throws an exception the contract does not declare | `` `{method}` of `{class}` does not have the signature that `{trait_name}` gives it `` (signature); `` `{method}` of `{class}` can raise an exception that the trait `{trait_name}` does not declare `` (throws) | `hir_checks/traits/trait_conformance.rs` | signature: unit test `test_class_with_wrong_param_type_emits_e0029`; throws: `exceptions/impl_throws_beyond_trait_contract.axle` |
| E0030 | A method called through a trait-typed receiver is not in the trait's contract | `` Trait `{trait_name}` declares no method `{method}` `` | `error::msg::oop` (`method_not_in_trait_contract`) | `oop/trait_method_not_in_contract.axle` |

E0029 has two factories: the signature half is the mismatch a reader expects,
and the throws half is the same contract applied to `!` sets, so a method that
throws beyond what the trait declares fails the same way.

### E0780–E0786, E0800 — impl-block diagnostics

An `impl Trait for Type { … }` block is validated at its declaration. One
wrong method or a wrong target drops the whole block, and every slot it
reserved is written with an error body so the write-once function table keeps
no placeholder. E0779 is retired: a block is written at
module level and the trait it names is the one it gives.

| Code | Trigger |
|---|---|
| `E0800` | the trait is not declared in the crate (the orphan rule) |
| `E0780` | the trait declares type parameters, or is named with type arguments |
| `E0781` | a method names one the trait does not declare |
| `E0782` | a required method has neither a method in the block nor a default |
| `E0783` | the type is given the trait by two blocks |
| `E0784` | the target is a type the crate declares, a class, a trait, a nullable, a type parameter, a generic struct template or an array of one |
| `E0786` | one method is written twice in one block |
| `E0029` | a method's signature is not the trait's (parameter names excepted) |

```axle
trait Two {
    fn a(self) : i32;
    fn b(self) : i32;
}

impl Two for i32 {      // E0782: `b` is never written
    fn a(self) : i32 { return 1; }
}
```

- **Emitted by:** `hir_builder::pre_passes::lower_decls` (`on_impl`, E0800),
  `hir_builder::type_def::TraitImplLowering` (E0780, E0781, E0782, E0029,
  E0783 for a repeated block, E0784 for a target the crate declares or that is
  wrong by kind, E0786) and `hir_checks::impl_target_shape` (E0784 for a
  generic struct of another crate, which needs the resolved definition).
- **Held by:** the `oop/impl_block_*.axle` compile-fail samples.

### E0801, E0802 — a method that names its trait

In a class, struct or enum body, `fn Shape::v(self)` gives the slot `v` of
`Shape` its own body. The path is matched against the implemented traits by
its last segment.

| Code | Trigger |
|---|---|
| `E0801` | the path names no trait the type declares, or a trait that declares no such method |
| `E0802` | two implemented traits declare the method and one plain member answers both |

```axle
trait Shape { fn v(self) : i32; }
trait Score { fn v(self) : i32; }

class Board : Shape, Score {   // E0802: name each trait
    Board() { }
    fn v(self) : i32 { return 1; }
}
```

- **Emitted by:** `hir_checks::traits::trait_qualified_members`.
- **Held by:** `compile_fail/oop/trait_qualified_member_serves_nothing.axle`,
  `compile_fail/oop/trait_shared_method_unqualified.axle`.

### E0803 — a redeclaration that changes the inherited signature

A trait may redeclare a method of a trait it extends, to document it in its
own terms (`InputStream` redeclares `Closeable`'s `close`). It is the same
contract, so the receiver, the parameters, the return type and the `!` set
stay those of the supertrait. A generic trait on either side is not compared.

```axle
trait Flush { fn flush(self) : i32; }
trait Sink : Flush {
    fn flush(self) : i64;   // E0803: Flush declares flush(self) : i32
}
```

- **Emitted by:** `hir_checks::traits::trait_redeclared_methods`.
- **Held by:** `compile_fail/oop/trait_redeclaration_changes_signature.axle`.

### E0785 — a bare call two traits answer

Two traits may each give one type a method of the same name: an
`impl A for i32` and an `impl B for i32` that both write `run`. A call through
a trait-typed slot or a bound names its trait and is unambiguous; a bare
`5.run()` names none, and is refused at the call with the qualified form,
`A::run(5)`, in the hint.

- **Emitted by:** `calls::traits::trait_fallback::try_impl_method`.
- **Held by:** `compile_fail/oop/impl_block_method_ambiguous.axle`,
  `compile_pass/oop/two_traits_one_method_name.axle`.

### E0774 — an ambiguous constructor call

A class may declare several constructors, and `new C(args)` (or a subclass's `super(args)`) selects
one by **arity first, then argument type**: the candidates whose parameter count equals the call's,
then those whose every parameter accepts the corresponding argument.

An argument the compiler would **widen** is assignable to every candidate that accepts the wider
type, so `new C(n)` with `n : i32` against `(i32)` and `(i64)` reaches both — the call names no
single constructor, and is refused rather than resolved by declaration order, which would run one
the source never selected.

```axle
class C {
    pub v : i64;
    C(a : i32) { self.v = a; }
    C(a : i64) { self.v = a; }
}

fn main() : i32 {
    let n : i32 = 1;
    let c : C = new C(n);     // E0774: both constructors accept an i32
    return c.v as i32;
}
```

The resolution lives in one place, `hir_builder/expr/mem/ctor_check.rs`, read by both the `new` site
and `super`. The chosen constructor is stamped on the allocation node (`HirAllocation::ctor_fid`),
so codegen calls it rather than re-selecting by class.

Whether an argument fits a parameter is the method overloads' own door
(`calls::resolution::arg_compatibility`), so the null layer is read the same way for a constructor:
`(C)` and `(C | null)` are told apart by an argument that may be null, and a non-null one fits both
(E0774).

E0774 names every candidate in its message.

**Fix:** pass a value whose type selects exactly one candidate, or give the
constructors different arities. A call where no candidate takes that many
arguments stays **E0006**.

Held by `classes/ambiguous_constructor_call.axle`,
`classes/ambiguous_constructor_null_layer.axle` and
`tests/samples/compile_pass/classes/ctor_overload_by_nullability.axle`; the resolving form is held by
`tests/samples/compile_pass/classes/multiple_constructors_resolve_by_arity.axle`.
`E0773` (a fixed-size field's non-constant `T[N](…)` fill) is the code before it,
and `E0774` is followed by `E0775`.

## Cross-crate resolution (E0028, E0036)

Raised by name resolution (`error::msg::name`) when a `use <dep>::…` path reaches into a declared dependency.

| Code | Meaning | Message | Emitted by | Held by sample |
|---|---|---|---|---|
| E0036 | The named item does not exist in the referenced dependency | `Crate `{dep}` has no item named `{item}`` | `error::msg::name` (`crate_item_not_found`) | unit test `test_workspace_missing_cross_crate_item_is_rejected` in `crates/2-sema/axle_sema/tests/pipeline/workspace.rs` |
| E0028 | The item exists in the dependency but is not `pub` | `` `{item}` is private to crate `{dep}` `` | `error::msg::name` (`crate_item_not_public`) | unit test in `crates/2-sema/axle_sema/tests/pipeline/workspace.rs` (the `secret` case) |

No compile-fail sample holds either code; the workspace tests do.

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

| Factory | Message | Hint |
|---|---|---|
| `import_not_under_path` | `` `{written}` does not export `{name}` `` | names the real home of the symbol; re-checking the spelling would be wrong advice, the name was already right |
| `import_names_nothing` | `No module exports `{name}`` | none can be suggested; the hint says it is a misspelling rather than a misplaced path |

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
`hir_builder/pre_passes/register_refusals.rs` (`stdlib_path_holds`); see
[`../../sema/pipeline/pre-passes.md`](../../sema/pipeline/pre-passes.md).
Samples: `tests/samples/compile_fail/import_errors/`.

## Signed / unsigned mixing (E0037)

| Code | Meaning | Message | Emitted by | Held by sample |
|---|---|---|---|---|
| E0037 | An arithmetic (`+ - * / %`), comparison (`== != < <= > >=`) or bitwise (`& \| ^`) operator whose two integer operands differ in signedness; also an implicit conversion across signedness at a `let`, an argument, or a return | `cannot mix `{signed_ty}` and `{unsigned_ty}` in one operation: one is signed, the other is not` | `HirType::join_numeric` (verdict `NumericJoin`), reported by `hir_builder/expr/binary/mod.rs` (`report_signedness_mix`) | `types/signed_unsigned_mix.axle` |

```axle
fn main() : i32 {
    let neg : i32 = -1;
    let one : u32 = 1;
    if (neg < one) { return 1; }   // E0037: i32 and u32 in one comparison
    return 0;
}
```

Both operands are well-typed and the *join* is what has no answer. `i32` and
`u32` have the same width, so nothing about the pair prefers either reading,
and whichever one a promotion picked would decide the result: read signed,
`-1 < 1` holds; read unsigned, `-1` is `4294967295` and it does not. C promotes
to unsigned and answers *false*. Axle refuses the join instead, and the cast the
user writes is the answer.

The rule is one sentence — **implicit numeric widening never crosses
signedness** — and it holds in every context, including the value-preserving
ones like `u32 → i64`.

Two exemptions, both because no join happens:

- **Shift counts.** A scalar `x << n` types as `x`, and the shift's witness is the
  left operand, so `u32 << i64` is legal as `i32 << i64` is. (A SIMD lane shift
  is different: its count must already be the lane type, and a mismatch is
  reported as E0001.)
- **Integer with float.** `u32 + f64` is `f64`, as `i32 + f64` is. The rule is
  about two integers.

A bare integer literal is not a mix: written against an integer operand it
takes that operand's type when the value fits, so `n != 4000000000` compares
two `u32`s and `s + 1` on an `i8` is an `i8`. Only an operand with a type of its
own can conflict.

**Fix:** convert one side explicitly, `… as u32`, so the program says which
reading it means.

## Negating an unsigned integer (E0038)

| Code | Meaning | Message | Emitted by | Held by sample |
|---|---|---|---|---|
| E0038 | Unary `-` whose operand is `u8` / `u16` / `u32` / `u64` | `` `-` has no meaning on `{ty}`: an unsigned integer has no negative values `` | `hir_builder/expr/coerce/unary.rs` (`check_operand_ty`) | `types/negate_unsigned.axle` |

```axle
fn main() : i32 {
    let a : u32 = 5;
    let b : u32 = -a;     // E0038: would be 4294967291
    println(b);
    return 0;
}
```

Refused despite being well-defined. Axle's integer operations wrap, so `-a` on
a `u32` holding 5 is 4294967291 — an answer, arrived at from an expression that
reads as "minus five". Nothing downstream mentions the gap, so the only way to
notice is to already suspect it.

`~x` stays legal on unsigned and is the useful one (`~(0 as u64)` is
`u64::MAX`); `0 - x` stays legal too, because a subtraction from zero says out
loud that it is one.

## Written numeric conversions (E0815–E0819)

`T::from(x)`, `T::clamp(x)` and `T::exact(x)` convert a number into an integer type
(`char::from(n)` into a character) and `T::MIN` / `T::MAX` name an integer type's
bounds; the head is a type, so every mistake is about what the type offers or what
it was handed.

| Code | Meaning | Message | Emitted by | Held by sample |
|---|---|---|---|---|
| E0815 | A conversion's argument is not a number | `` `{target}::{call}` converts a number, but this argument is a `{found}` `` | `hir_builder/expr/primitive_members/convert.rs` | `types/from_of_a_string.axle` |
| E0816 | A member a primitive type does not have, or the type written as a value | `` `{target}` has no member `{member}` `` | `hir_builder/expr/primitive_members/mod.rs` | `types/primitive_type_has_no_such_member.axle` |
| E0817 | A conversion called with other than one argument | `` `{target}::{call}` takes one argument, but got {found} `` | `hir_builder/expr/primitive_members/convert.rs` | `types/conversion_with_two_arguments.axle` |
| E0818 | A conversion on a type that is not an integer (or `from` on a type that is neither an integer nor `char`) | `` `{target}::{call}` does not exist: the target is not an integer type `` | `hir_builder/expr/primitive_members/convert.rs` | `types/conversion_into_a_float.axle` |
| E0819 | `T::exact` given a float | `` `{target}::exact` takes an integer, but this argument is a `{found}` `` | `hir_builder/expr/primitive_members/convert.rs` | `types/exact_of_a_float.axle` |

```axle
let n : i8 | null = i8::from("12");   // E0815: a string is not a number
let w : i32 = i32::WIDTH;            // E0816: no such member
let k : i8 = i8::exact(2.5);          // E0819: a float names no exact integer
```

**Fix:** pass an integer or a float, call the member the type has, and for a
float use `T::from(x)` (`null` for a fraction) or round it first.

## Shared allocation & construction (E0031, E0034, E0039, E0789)

A `Shared<T>` is a refcounted block with a `{strong, weak}` header in front of
the object's fields. Four constructions put a value where that header is
missing or wrong, and each one is refused.

| Code | Meaning | Message | Emitted by | Held by sample |
|---|---|---|---|---|
| E0031 | `share new T(…)` where `T` is a stdlib handle class: its value is an `i64` registry handle, not a heap struct | `` `{name}` cannot be shared with `share new`: it is a library class that names a system resource `` | `hir_builder/expr/mem/allocation.rs` | `concurrency/shared_handle_class.axle` |
| E0034 | A plain `new T(…)` (an owned allocation with no refcount header, typed `HeapOwned<T>`) is put into a `Shared<T>` slot (a `let`, store, `return`, argument, field, payload or `super(...)` argument) | `` `new {name}(...)` gives an object with one owner, but a `Shared<{name}>` is expected `` | `assignability::plain_new_into_shared`, rejected by `slot_fit::fit_to_declared_slot`, the door every `let`, store, `return`, argument, struct field, enum payload and `super(...)` argument goes through | `memory/plain_new_into_shared.axle` and its `_store`, `_arg`, `_field`, `_payload`, `_super` siblings |
| E0039 | `share x` / `unshare s` where the payload has no class beneath its pointer wrappers | `` `{op}` takes an object, but this value is `{found}` `` | `hir_builder/expr/dispatch/calls/intrinsics/shared_call.rs` (`share`, `unshare`) | `concurrency/shared_wrap_non_class.axle` |
| E0039 | an ownership verb whose operand is in the wrong tier: `share` of a `Shared<T>` or `Weak<T>`, `unshare` / `downgrade` of anything but a `Shared<T>`, `upgrade` of anything but a `Weak<T>` | `` `{verb}` takes {takes}, but the operand is `{found}` `` | `hir_builder/expr/dispatch/calls/intrinsics/shared_call.rs` (`refuse_operand_tier`) | `memory/share_of_a_shared_handle.axle`, `unshare_of_an_owned_object.axle`, `downgrade_of_an_owned_object.axle`, `upgrade_of_a_shared_handle.axle` |
| E0789 | `share x` where `x` is a `struct` or `enum` value (nullable included), not an owned pointer | `` `{found}` is a struct or an enum value, which has a single owner and cannot be shared `` | `hir_checks/types/shared_value_type.rs` | `memory/share_of_a_struct.axle`, `memory/share_of_an_enum.axle`, `memory/share_of_an_enum_with_a_payload.axle`, `memory/share_of_a_nullable_struct.axle` |

```axle
class Report {
    data : i64,
    Report(d : i64) { self.data = d; }
}

fn make() : Shared<Report> {
    return new Report(42);     // E0034: a plain new has no refcount header
}
```

E0034 is the unsound promotion the assignability rules would otherwise allow.
A function's return type keeps a redundant owning layer (`Shared<T*>` is
`HeapShared<HeapOwned<..>>`), so `return new T(…)` matches the `T → Shared<T>`
widening arm. At runtime the shared inc/dec/free would read the counts off
unrelated memory and corrupt the heap, a segfault rather than a diagnostic.

E0039 rests on the same fact. Both transitions move an object's **fields** behind
a refcount header, copying the size of the source type, so a primitive has neither
fields to copy nor a size the allocator was told about. `share new T[n]`
is not this case: an array operand is the allocation itself, typed as the handle
(`share_array_allocation` in the same module).

E0789 is the value-type half. `HirType::User(id)` spells a class and a struct the same way, and
whether `id` is a value is read off its definition, which a body being lowers cannot see for a type
declared further down, so the check runs once the type table is whole (`shared_value_type`).

It reads the operand's *type*: a bare `User(id)` (or a nullable of it) is a value, while
`new Rect()` is a `HeapOwned` pointer and shares like a class, so `Shared<Rect>` as a written type
stays legal. Codegen has no lowering for a value operand: the refcounted block wraps an object
*pointer*.

Sharing a value type is not decided; declare the type as a `class` to share it.

**Fix:** construct the value shared (`share new T(…)`), share an existing value
(`share new Foo(…)`, which `unshare` recovers), or copy a
primitive by assignment, which needs no refcount.

## Member access & class construction (E0027, E0740, E0741, E0743–E0747, E0760, E0761)

Raised in `error::msg::oop` / `error::msg::access` / `error::msg::flow` when a class member is reached the wrong way or a class is constructed like a struct.

The constructor and the brace literal leave a field in the same state: zero. A
zero word is harmless for an `i32` and a valid value for a `T | null`, but for a
non-nullable heap field it is a null pointer that the synthesised destructor or a
later access dereferences. The codes below catch that state before it reaches
codegen.

| Code | Meaning | Message | Emitted by | Held by sample |
|---|---|---|---|---|
| E0027 | A static member reached with `.` instead of `::` | `static member `{method}` on `{receiver}` must be reached with `::`, not `.`` | `error::msg::oop` (`static_access_via_dot`) | `static_access_via_dot.axle` |
| E0740 | A constructor may complete with a non-nullable heap field unassigned on some path | ``The constructor of `{class}` can end without giving a value to `{field} : {ty}```; for a class with no constructor: `` `{class}` has no constructor, so its field `{field} : {ty}` never gets a value `` | `hir_checks/ctor_field_init/` (`HirProgram::null_places_when_zeroed`) | `classes/ctor_shared_field_conditionally_unassigned.axle` |
| E0741 | `ClassName { field: … }` brace initialisation on a `class` or `exception` | `` `{name}` is a class, and `{name} { … }` builds only a struct `` | `error::msg::oop` (`brace_init_on_class`) | `oop/brace_init_on_class.axle` |
| E0741 | `new Name(…)` on an `enum` or a `trait`, shared included | `` `{name}` is an enum, and `new` does not build one `` (`a trait`) | `error::msg::oop` (`new_on_enum`, `new_on_trait`) | `enums/new_of_an_enum.axle` |
| E0743 | `Name { … }` omits one or more fields of a struct | `` `{name} { … }` gives no value to {missing} `` | `hir_builder/expr/mem/struct_literal.rs` | `structs/partial_literal.axle` |
| E0744 | `Name { f: a, f: b }` names the same field twice | `` `{name} { ... }` sets `{field}` twice — both writes reach the same slot `` | `hir_builder/expr/mem/struct_literal.rs` | `structs/duplicate_literal_field.axle` (raises E0744 and E0743 together) |
| E0745 | An argument label that does not match the parameter in front of which it is written | `argument {position} is named `{written}`, but parameter {position} is `{declared}``; or `` `{callee}` has no parameter named `{written}` `` | `hir_builder/expr/dispatch/calls/args/named_args.rs` | `functions/named_argument_wrong_name.axle` |
| E0746 | retired (see Limits / Uncabled) | — | — | — |
| E0747 | `Name { …, ..base }` where `base` is not a `Name` | `` `..base` in a `{expected} { … }` must be a `{expected}`, but it is `{found}` `` | `hir_builder/expr/mem/struct_literal.rs` (`fill_from_spread`) | `structs/struct_spread_wrong_type.axle` |
| E0760 | A `struct` field default that the expression alone does not settle | `the default for `{name}.{field}` is not a constant — a struct default is evaluated at every literal that omits the field` | `hir_builder/type_def/field_default.rs` | `structs/field_default_reads_a_name.axle` |
| E0804 | A call reaching a stdlib generic body that compares (`==`), hashes (`hash_key`) or orders (`compare`, `sortKey`) a value with no word: a struct, a tuple, a `T[N]`, a vector, a function value | `` `{callee}` {verb}, which it cannot do with a `{ty}` `` | `hir_checks/types/carried_element_ops.rs` | `generics/collection_of_structs_compared.axle` |
| E0761 | `a == b` / `a != b` where an operand is an aggregate (a struct, tuple, `T[N]`, vector or function value) | `` `{ty}` has no equality: it is compared as a whole value, and only scalars, addresses, strings and enum tags are `` | `hir_checks/types/aggregate_equality.rs` | `operators/struct_equality_has_no_lowering.axle`, `operators/function_equality_has_no_lowering.axle` |

**E0740 and E0777 explained.** Both codes name the same zero-initialised state.
E0740 is the constructor that finishes without writing a non-nullable heap field,
and the message is per field. A class that declares **no** constructor gets the
second E0740 message at the field's declaration, because the line the author must
change is the field, not a constructor that does not exist. A `struct` is exempt
(its brace literal is checked by E0743), and so is a class synthesised from stdlib
metadata, whose constructor lives in the stdlib build. An exhaustive `match` whose
every arm writes the field counts as writing it; one arm that does not still raises
E0740.

Which types have no zero is one question, `HirProgram::null_places_when_zeroed`:

| Field type | Owed by the constructor |
|---|---|
| object, array, `string`, `Shared<T>`, `Weak<T>`, function | the field |
| struct | each such place inside it, paid by `self.pair = …` or by `self.pair.left = …` |
| tuple holding one | the whole tuple |
| enum whose variant numbered zero holds one | the whole enum |
| number, `bool`, `T \| null`, `T[N]`, enum whose variant numbered zero is empty | nothing: zero is a value |

**E0743 and E0744.** A brace literal stores the slots it names and no others, so an
omitted field keeps its zero bytes: `0` for a number, null for a `string`, an array
or an object reference. The check tracks which **slot** each written name resolved
to, not a count of names, so a repeated name cannot make a literal look complete.
A literal that repeats one field and omits another raises both codes, as two
separate mistakes.

```axle
struct Q {
    a : i32;
    b : i32;
}

fn main() : i32 {
    let q = Q { a: 1, a: 2 };   // E0744 (a set twice) and E0743 (b omitted)
    return q.a;
}
```

**Fix:** supply every field, or declare the optional ones `T | null`.

**E0741.** A class carries a runtime type tag and, for a subclass, an inherited
layout that brace-init cannot populate. Build it with `new ClassName(...)`; brace
initialisation is for plain `struct` value types.

The other direction is the same code: an enum is written as one of its variants, and a
trait is only a contract, so `new` builds neither.

**E0745.** A label annotates a position; it does not move the value. A label that
names a different parameter of the same callee, a name the callee does not have,
or a label at a call whose declared parameters are not reachable (a variadic
builtin) is refused. A label is never silently dropped, because a dropped label
reads as correct while the call does something else. Reordering is refused rather
than implemented; see `hir_builder/expr/dispatch/calls/args/named_args.rs`.

**E0747.** The spread reads each unsupplied field out of the base **by slot**, so a
base of another type reads whatever sits at that offset. Refused rather than
coerced, because two structs' slots have no correspondence. The fields the base
would have supplied then report as omitted (E0743).

**E0760.** A default is not evaluated at the declaration. It stands in for what
the author would otherwise have typed inside the literal, so it is lowered at
**each literal's site**, in that scope. A default that reads `g` reads whatever
`g` means at each literal:

```axle
let g : i32 = 4;

struct S {
    a    : i32 = g;     // E0760: `g` is resolved at every literal that omits `a`
    need : i32;
}

fn far() : i32 {
    let g : i32 = 99;
    let s = S { need: 1 };   // here `a` would be 99
    return s.a;
}
```

Accepted defaults are literals, operators over them, a `::` path, a literal of
another struct built from those, and an array literal in either shape
(`[e, …]` or `T[N](v)`). A **class** field is exempt: its default is lowered in
the constructor, one place and one scope, so `px : i32[] = new i32[8]` stays
legal there.

**E0761.** `==` is content equality. It lowers to a numeric compare on a scalar,
`__stringEquals` on a `string`, the tag of a payload-free `enum`, or — for a
struct, an enum with a payload and a class — a call of the type's `equals`. A
type with none of those has no `==`: an enum with a payload is never compared by
tag alone, two objects are never compared by address. Fix by `@derive(Eq)` on the
type (or a hand-written `equals`), by comparing the parts, or by `===` when the
address is what is meant. A tuple, a `T[N]`, a vector and a function value are
refused too. `x == null` on a nullable aggregate stays legal: it is a
present-flag test and never looks at the payload.

**E0804.** A stdlib generic body is written once over `T` and carried into the
program per instance. Its `==`, `hash_key`, `compare` and `sortKey` act on a
word: a number, a string, an enum's tag, a class's address. An instance over a
struct has none, and the refusal is placed at the user's call that reaches such
a body, directly or through another carried body (`contains` calls `indexOf`).
An instance nobody calls is dropped before codegen, so `ArrayList<P>` with
`add` and `get` alone compiles.

**Fix (E0027):** write `<Type>::<method>(...)`. The `.` operator is for instance
members.

## Integer intents (E0810–E0811)

`wrappingAdd`, `wrappingSub`, `wrappingMul`, `wrappingNeg`, `saturating*` and
`checked*` state what an overflow means for **one** integer width, so the receiver
and the operand are the same integer type (a literal takes it when it fits). Both
mistakes are refused where the call is lowered
(`hir_builder/expr/dispatch/calls/intrinsics/integer_intents.rs`).

| Code | Meaning | Message | Emitted by | Held by sample |
|---|---|---|---|---|
| E0810 | An operand that is not the receiver's own integer type | `` `{method}` needs an operand of the receiver's own type `{receiver}`, but got `{operand}` `` | `error::msg::integer_intent` (`integer_intent_operand_mismatch`) | `operators/int_intent_operand_of_another_type_is_e0810.axle` |
| E0811 | The wrong number of arguments: `wrappingNeg` takes none, the others one | `` `{method}` takes {expected}, but this call passes {found} `` | `error::msg::integer_intent` (`integer_intent_arity`) | `operators/int_intent_wrong_argument_count_is_e0811.axle` |

**Fix:** convert the operand to the receiver's type first (`x.wrappingAdd(y as i32)`),
or convert the receiver; give each method the argument count it takes.

## Bounded integers (E0805–E0809, E0820–E0822)

A type written `i32<0..28>` is an integer slot with a window (see
[`../../language/types.md`](../../language/types.md)). The window is checked where
the type is read into a `TypeId` (E0805–E0807, E0809, `hir_builder/types/`), where a
constant meets it (E0808, `hir_builder/expr/coerce/window_store.rs`), where a cast
names it (E0821, `hir_builder/expr/coerce/type_ops.rs`), by the contract check that
follows the window proof (E0820, `hir_checks/types/window_contract.rs`) and by the
foreign-boundary check (E0822, `hir_checks/ffi/bounded_foreign.rs`).

| Code | Meaning | Message | Emitted by | Held by sample |
|---|---|---|---|---|
| E0805 | The window holds no value: `lo..hi` with `hi <= lo`, or `lo..=hi` with `hi < lo` | `` The window of `{ty}` is empty, so no value fits it `` | `error::msg::bounded` (`empty_bounded_window`) | `types/bounded_window_is_empty.axle` |
| E0806 | A bound outside the base type's values, or a name that is no integer constant | `` the bound `{bound}` is outside the values of `{base}`, which holds `{lowest}` through `{highest}` ``; `` `{name}` is not an integer constant, so it cannot bound a type `` | `error::msg::bounded` (`bound_outside_base`, `bound_not_an_integer_constant`) | `types/bounded_bound_outside_the_base_type.axle` |
| E0807 | A window on a type that is not an integer | `` only an integer type takes a window, and `{base}` is not one `` | `error::msg::bounded` (`window_on_non_integer`) | `types/bounded_window_on_a_float.axle` |
| E0808 | A constant stored into a bounded slot outside its window | `` The value `{value}` does not fit in `{ty}` `` | `error::msg::bounded` (`constant_outside_window`) | `types/bounded_constant_outside_its_window.axle` |
| E0809 | A bounded integer where no store checks it, or a `++` / `--` / path-less compound assignment into a bounded slot | `` `{ty}` cannot be used here, because nothing would check the values stored ``; `` This update stores into `{ty}` without a check that the result fits `` | `error::msg::bounded` (`window_where_nothing_checks_it`, `step_of_bounded_slot`) | `types/bounded_window_in_an_element_type.axle` (the window), `types/bounded_step_is_e0809.axle` (the step) |
| E0820 | A value stored into a bounded slot that no guard proves inside its window | `` the value stored here is not proven to be inside `{ty}` `` | `error::msg::bounded` (`value_not_proven_inside_window`) | `types/bounded_local_takes_an_unknown_value.axle` |
| E0821 | `as` written into a bounded integer type | `` `as {ty}` does not check that the value fits `` | `error::msg::bounded` (`cast_into_bounded`) | `types/bounded_cast_skips_the_proof.axle` |
| E0822 | A bounded integer on an `extern` declaration or an `extern "C"` function | `` `{ty}` cannot be used on an `extern` function: code outside Axle is not checked `` | `error::msg::bounded` (`bounded_across_the_foreign_boundary`) | `types/bounded_across_the_c_boundary.axle` |

**A bounded type is a contract proven at compile time.** A value that is not a
constant and cannot be shown inside the window is **E0820**, never a run-time trap:
the interval analysis runs in every configuration (`-O0`, `axle check`, the editor),
so a program is refused alike at every optimisation level. Guards that prove a
store, in `types/bounded_param_proven_by_an_early_return.axle`,
`types/bounded_local_proven_by_a_conjunction.axle`,
`types/bounded_remainder_of_a_guarded_value.axle`,
`types/bounded_slot_read_from_another_bounded_slot.axle` and
`types/bounded_parameter_passed_on_to_another.axle`.

## Inheritance graph (E0001 subclasses-Exception, E0032 cycle, E0033 multiple bases, E0040–E0041 `super`)

Enforced by `hir_builder/pre_passes/inheritance_check.rs`, which runs once every
class id is registered, so it sees the **complete** base chain regardless of source
declaration order. The `super(...)` rows are raised later, at the `super(...)`
statement itself (`hir_builder/stmt/super_call.rs`), where the chain is walked for
the constructor the call reaches.

| Code | Meaning | Message | Emitted by | Held by sample |
|---|---|---|---|---|
| E0001 | A user `class` subclasses `Exception`, directly or transitively | `` `class {name}` cannot extend an exception `` | `error::msg::exception` (`class_extends_exception_forbidden`) | `classes/class_extends_exception_forbidden.axle` |
| E0001 | An `exception` whose first field is not a `string` (it declares `message` after another field) | `` The first field of `exception {name}` must be `message : string`, but it is a `{found}` `` | `error::msg::exception` (`exception_message_slot`) | `exceptions/exception_message_declared_after_another_field.axle` |
| E0032 | An inheritance cycle: a class's base chain reaches itself | `` Class `{name}` extends itself through its base classes `` | `inheritance_check.rs` | `classes/inheritance_cycle_with_new_terminates.axle` |
| E0033 | A class named in a `:` list, which holds the traits a type declares; a base class is written `extends` | `` `{base}` is a class, and the `:` list of `{name}` names the traits it declares `` | `hir_builder/type_def/class_inherit.rs` (`lower_class_inheritance`) | `oop/class_in_the_trait_list.axle` |
| E0040 | `super(...)` in a class that declares no base class | `` `super(...)` in `{class}`, which declares no base class, has no class above it to call `` | `hir_builder/stmt/super_call.rs` | `classes/super_in_class_without_base.axle` |
| E0041 | `super(...)` where no class from the base up the chain declares a constructor | `` `super(...)` has no constructor to call: neither `{base}` nor a class above it declares one `` | `hir_builder/stmt/super_call.rs` | `classes/super_base_declares_no_constructor.axle` |
| E0777 | A derived constructor may complete without reaching any `super(...)`, and the nearest ancestor with constructors has no zero-argument entry | `` The constructor of `{class}` can end without calling `super(…)`, so the fields of `{base}` have no value `` | `hir_checks/ctor_field_init/` (the E0740 dataflow) | `classes/derived_constructor_without_a_super_call.axle` |
| E0778 | A second top-level `extern "C" fn` binding one uncatalogued C symbol. See [E0778](#e0778--one-c-symbol-one-binding). | see the detail section | `hir_builder/pre_passes/native_symbol_collision.rs` | `ffi/duplicate_native_symbol.axle` |

E0001 is refused in `error::msg::exception` and is order-independent: `class A : B`
with `class B : Exception` is rejected whichever is declared first. The
`exception` declaration and stdlib modules are exempt.

E0032 reports each class that is genuinely part of the cycle, not the tails
that merely descend into it, so the error count is the cycle size.

```axle
class A : B { }
class B extends A { }     // E0032: A -> B -> A
```

E0040 and E0041 describe a single supertype and a missing constructor:
`super(...)` names the class above, so a class without a base has nothing to call
(E0040), and a base chain with no constructor written on it has nothing to reach
(E0041). The compiler synthesises no constructor, so only a constructor written on a
class is reachable.

E0777 is the derived-constructor half of E0740: an inherited field that no
constructor on the path writes reads back as `0` or `null`, silently. The hint is to
call `super(…)` on every path that completes.

**Fix:** break the loop (E0032) and keep the hierarchy a tree; declare the base
(E0033 allows one base and any number of traits); call the base's constructor on
every path (E0777).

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
- **Single source:** `HirType::print_rendering` (in `axle_hir_core`) carries the set: this
  refusal takes its `None`, and codegen's `coerce_print_arg` transcribes the
  `PrintRendering` it returns.
- **Raised by:** `hir_checks/types/print_args.rs`, a late check, because refusing
  during lowering would abort before the checks that report the real fault (a
  `for … of` over an integer, whose untyped binding was what reached the print).
- **Message:** `` A `{ty}` cannot be printed ``.
- **Held by:** `builtins/print_of_a_struct_value.axle`.

```axle
struct P { x : i32, }

fn main() : i32 {
    let p = P { x: 1 };
    println(p);          // E0775: a value-type struct has no text form
    return 0;
}
```

**Fix:** print the fields, or print the result of a `toString()` method you define.

### E0776 — struct pattern on a value

- **Trigger:** `Name { field, … }` in front of a value-type `struct` scrutinee.
- **Not triggered:** a `class` / `exception` scrutinee, including one behind
  `T | null` (which is the pointer itself); an empty field list (`Vec2 {}`),
  which reads nothing.
- **Why:** each listed field is read through the scrutinee's address, and a
  `struct` value is the aggregate itself, with no address to read through.
- **Message:** `` A `{ … }` pattern takes an object apart, and `{actual_ty}` is a struct ``.
- **Held by:** `structs/struct_pattern_on_a_struct_value.axle`.

**Fix:** read the fields directly, from the value.

### E0778 — one C symbol, one binding

- **Trigger:** a second top-level `extern "C" fn` binding the same
  **uncatalogued** C symbol, through `@link(symbol = …)` or its own name.
  Raised on the second declaration, which carries a label on the first.

```axle
@link(symbol = "strlen")
extern "C" fn len64(s : string) : i64;

@link(symbol = "strlen")
extern "C" fn len32(s : string) : i32;   // E0778: strlen is already bound
```

- **Not triggered:** a symbol with a row in `axle_common::abi::runtime_fn` (declared
  once from its row; a divergence is judged by E0764); the stdlib build, whose
  overloads share a mangled stem by construction; two declarations of the same name
  (E0003).
- **Why:** codegen shares one declaration between bindings that marshal alike
  and leaves a differing twin under a suffixed name (`@strlen.1`) that no object
  provides. Pass 1 cannot tell which pairs marshal alike, so the rule refuses
  every second binding.
- **Scope:** one crate's declarations per run.
- **Message:** `` `{func}` binds the C symbol `{symbol}`, which `{first}` already binds ``; **label:** `` second binding of `{symbol}` ``.
- **Raised by:** `hir_builder/pre_passes/native_symbol_collision.rs`.
- **Held by:** `ffi/duplicate_native_symbol.axle`.

## Enums (E0001 factories)

Enum declaration, construction and pattern diagnostics share the generic
`E0001` code (named `SemanticError` factories in `error/msg/flow.rs`). They
fire in `hir_builder/type_def/enum_.rs` (declaration), the variant-ctor
lowering (`hir_builder/expr/dispatch/calls/path/enum_ctor.rs`), and pattern
lowering and exhaustiveness (`hir_builder/expr/ctrl/match_expr/`).

| Factory | Trigger |
|---|---|
| `enum_backing_not_integer` | `enum E : T` where `T` is not a signed integer |
| `enum_discriminant_not_const` | a `= …` discriminant that isn't a constant integer fold |
| `enum_discriminant_out_of_range` | a discriminant that doesn't fit the backing type |
| `duplicate_enum_discriminant` | two variants resolve to the same tag (`` `{enum_name}::{variant}` has the value {value}, which `{enum_name}::{previous}` already has ``) |
| `enum_payload_unsupported` | a payload field that is none of: a scalar, a payload-free enum, a `string`, an owning object, a `Shared<T>` / `Weak<T>`, a dynamic `T[]` |
| `enum_ctor_arity` / `enum_ctor_arg_type` | wrong payload arg count / type at `E::V(…)` |
| `variant_pattern_on_non_enum` | an `E::V` pattern against a non-enum scrutinee |
| `unknown_enum_variant` | a variant name the enum doesn't declare |
| `variant_pattern_arity` | a variant pattern binding the wrong field count |
| `match_not_exhaustive_enum` | a `match` missing variants (names the gap) |

## Top-level constants (E0720)

| Code | Meaning | Message | Emitted by | Held by sample |
|---|---|---|---|---|
| E0720 | A top-level global (`const` / `let`) has no initialiser, or its initialiser is not a constant expression (a literal, an operator over constants, another constant; a call, an unknown name or a cycle is refused) | `Top-level global `{name}` must be initialised by a constant expression`; a name that is not a constant (a function, a local, a misspelt name or a file-scope `var`): `Constant `{reader}` reads `{name}`, which is not a constant` | `hir_builder/pre_passes/global_const_eval.rs`, `hir_builder/pre_passes/global_constants.rs`, `error/msg/globals.rs` | `globals/non_const_initializer.axle`, `globals/const_cycle.axle`, `globals/const_mutable_global.axle` |

A type clash between the annotation and the constant (`` Top-level global `{name}` is declared `{expected}`, but its initialiser is `{found}` ``), two operands with no common type (`Constant `{name}`: `{lhs}` and `{rhs}` cannot meet under `{op}``) and a result outside its type or a shift count outside the width are **E0001**; each is reported once.

## See also

- [`../catalogue.md`](../catalogue.md) — the master index of every code
- [`ownership-and-bounds.md`](ownership-and-bounds.md) — Ownership, bounds, and iteration
- [`unimplemented.md`](unimplemented.md) — Unimplemented language features and the unsafe gate
- [`closures-and-arrays.md`](closures-and-arrays.md) — Closures, array spread, and join
- [`concurrency.md`](concurrency.md) — Concurrency — dispatch, verbs, and what a task may borrow
- [`simd.md`](simd.md) — SIMD — vector method dispatch and loop hints
- [`internal-and-codegen.md`](internal-and-codegen.md) — Internal invariants and codegen errors

## Limits / Uncabled

Codes that are declared but cannot fire, or that are reserved.

| Code | State | Why it cannot fire / where it would plug in |
|---|---|---|
| E0007 | retired slot, no variant | the number is held so it is not reused; no pass emits it |
| E0020 | never minted | a gap in the numbering, kept for symmetry with E0021; no emission site |
| E0022 | retired, variant kept | named "instantiate abstract class"; the `abstract` keyword is not in the language, so nothing emits it |
| E0023 | retired, no variant | named "abstract method in a non-abstract class"; nothing emits it |
| E0024 | retired, no variant | named "non-abstract class leaves an inherited abstract method unimplemented"; nothing emits it |
| E0025 | retired, no variant | named "call statically resolves to an abstract method"; nothing emits it |
| E0746 | retired, no variant | named "a class field declaring a default"; a class field's default is lowered in the constructor, so no error is raised |
| E0768 | reserved | no variant carries it; the slot is held so it is not reused |

E0022 keeps its variant and wire spelling; the others are listed only in the
`error/code.rs` header. No site in `crates/` raises any of them.
