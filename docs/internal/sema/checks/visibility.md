# Member visibility — the ladder, and the one place it is enforced

**What this page covers.** Which code may reach a class member, a field or a
method alike, how that answer is computed, and where the rule is applied so that
no call site can forget it. A member is visible to a set of places, and a
marker such as `pub(file)` widens that set. Without a single resolver, each
access path would decide visibility its own way and one of them would be wrong.

One ladder answers for both kinds. The rung, the module that declared the
member and the type that declared it form a `Sight` triple, and
`hir_builder::visibility::is_visible_here` is the single resolver over it.

```text
  access site ──► Sight { rung, declaring module, declaring type } ──► is_visible_here
                                                                       ├─ true  → lowering continues
                                                                       └─ false → E0004 (field or method)
```

## The ladder

Five rungs. Four name a **place**, nested, so each admits everything the
one before it did; the fifth names a **set of types**.

| `axle_ast::Visibility` | marker | admits |
|---|---|---|
| `Private` | *(none)* | the declaring class — for a `struct` or `enum`, **open**: as visible as the struct itself (`Public`), narrowed only by a written rung |
| `Derived` | `pub(derived)` | the declaring class and every type deriving from it |
| `File` | `pub(file)` | the file the declaration is in |
| `Crate` | `pub(crate)` | the crate the declaration is in |
| `Public` | `pub` | everywhere, across the crate boundary |

`Derived` is answered by the inheritance relation
(`LowerCtx::is_subclass_or_same`), not by the module key, so a subclass
and a trait implementer are admitted alike. Every other rung is a
comparison of module keys.

`Visibility::Private` renders as `unmarked`, not as `private`: the
language has no `private` keyword, and a diagnostic quoting one sends the
reader looking for it.

## The unmarked rung follows the declaration form

`hir_builder::visibility::resolve_rung` is the one table that answers it, and
it asks one question: which is the smallest scope enclosing the declaration?

A `class` hides its state behind its methods, so an unmarked class field
is the class's own. A `struct` *is* its state — it declares nothing else
— so hiding its fields from the code that declared it would leave
`Vec2 { x, y }` unreadable in the file that wrote it.

`visibility::resolve_rung` resolves that when the declaration is
lowered, so what reaches the check is the resolved rung and the check has
no second question to ask. Resolving it at the parser instead would put
`pub(file)` into `axle fmt`'s output on every struct field, rewriting a
source its author never wrote.

## The module key

[`ModuleKey`](../../../../crates/2-sema/axle_sema_lowering/src/hir_builder/module_key.rs)
is `Stdlib`, or `User { krate, file }`. A module *is* a file: the language
has no `mod` keyword and `axle_project` resolves an import to one file.

The pair rather than the `SourceId` alone, because sema's own workspace
tests build every crate through `tokenize`, which stamps
`SourceId::ANONYMOUS` on all of them — a key made of the id alone would
make every crate one module and retire the cross-crate refusal inside the
very tests that assert it.

The stdlib is **stamped**, never derived from a span. A stdlib class is
materialised at the `use` site that named it, so the span on its
`HirTypeDef` points at the *user's* file; a key read off that span would
report the user's own module and open a container's implementation to
user code. Registering a parameterless stdlib class in the local name table
like a user declaration would let `sb.cap = 999999` on a `StringBuilder`
compile clean. Guarded by `compile_fail/classes/private_field_stdlib_class_write`
and its generic sibling.

`ctx.current_module` is set at one place — `declaration_visitor`'s walk,
the seam both the registration pass and the lowering pass cross. Not from
the expression's span: a trait's default body and a `when` method are
grafted onto classes declared in other files.

> **Unverified:** the single write site of `ctx.current_module` in `declaration_visitor` was not located by search; only its reset in `hir_builder/ctx/crate_ctx.rs` was confirmed.

## Where the check lives

One point per kind of access, and each is the point where that access is
**built** — never at the call sites, which is the same lesson twice.

A **field** is asked in `lookup_field`
([`expr/access_grp/access.rs`](../../../../crates/2-sema/axle_sema_lowering/src/hir_builder/expr/access_grp/access.rs)),
the one function every path to a field's index goes through — a read, a
write, `obj?.field`, a destructuring pattern. It was three call sites
before, and `obj?.field` and destructuring were the two that had forgotten
it. A check a caller can forget is a check that will be forgotten.

A **method** is asked in `finish_method_call`
([`expr/dispatch/calls/method/finish.rs`](../../../../crates/2-sema/axle_sema_lowering/src/hir_builder/expr/dispatch/calls/method/finish.rs)),
which every built method call passes through — the instance form and the
`ClassName.method(…)` form alike. Deliberately not in the resolvers: those
also answer a *type query* (`method_param_types` asks what a method's parameters
are, to type an unannotated lambda), and a query that reported a refusal
would diagnose a call the user never wrote.

Resolution stays blind to the rung and the **winner** is checked, so a
marker can never silently decide which overload wins. The `Sight` rides on
`ResolvedMethod` rather than being looked up again: by then the caller holds
a `MethodId`, and the table is keyed by name — a second lookup is a second
chance to find a different entry.

A refused member still resolves: lowering continues on what it found, so one
access yields one diagnostic rather than a cascade.

## `declared_by`, not the class the layout belongs to

`FieldLayoutEntry` carries `declared_by: Option<TypeId>` — the class that
**wrote** the field. A `MethodEntry` does not store it: `declared_by` *is* the
key its table is under, and resolution already returns it, so a stored copy
could only disagree. Either way it is the declaring class, not the receiver's:
a flattened layout carries a base's fields and `base_chain` reaches a base's
methods, and inheriting one does not grant the subclass a reach its author
never gave.
It is also the class E0004 names, so the reader is sent to the
declaration they must actually widen. `None` on a synthesised entry,
which no user source can reach.

## The stdlib short-circuit

When `ctx.opts.is_stdlib_module` is set, `is_visible_here` returns `true` for every rung. It is set only when
the *source being compiled* is a stdlib module, so it grants user code
nothing. The cost is stated rather than hidden: there is no member
confidentiality **inside** the stdlib, listed in the Limits table below.

What crosses *out* of it is a different question, and the blob answers it: a
stdlib member's declared rung is exported in `HirFunctionExport::visibility`
and read back when a user crate registers the class. `pub(file)` and
`pub(crate)` name scopes inside the stdlib and a user crate is neither, so
both are exported as the unmarked rung says — the projection is
`exported_rung` in `axle_stdlib`'s build, written once for the two producers
that build an export.

## E0004

The message names the field, the class that declared it, the rung, and
who that rung admits; the hint names the markers that widen it. Built by
`SemanticError::field_not_visible`
([`error/msg/access.rs`](../../../../crates/2-sema/axle_sema_base/src/error/msg/access.rs)).

```
Cannot access field `value` of `Counter` - it is unmarked, so only
`Counter` itself reaches it.
Help: Mark it `pub(derived)`, `pub(file)`, `pub(crate)` or `pub` on its
declaration to widen it.
```

## Not covered

- A **struct literal** (`S { … }`) may still initialise a field that is
  not visible at the literal. Refusing it would put the migration on the
  corpus's most common construction. The *write* through an existing
  value stays refused.
- A **constructor** takes no rung: a class you can name is a class you can
  build, and `new C()` reaches no name the ladder governs.
- A **trait member** takes no marker of its own — it is as visible as the
  trait. A trait exists to be called through, so a rung that could refuse its
  own contract would be a promise with no way to keep it.
- No `pub(super)` / `pub(in path)`: Axle has no nested module hierarchy
  to address.

## The reserved namespace stays reserved

A `__` prefix names an internal namespace carrying three jobs besides privacy
— collision refusal, builtin dispatch key, ABI symbol name — and
`HirFunction::visibility` is derived from it, which the relational discharges
read to claim a class's own methods are the complete set of a helper's call
sites. A widening marker on such a name would leave the method reachable while
that derivation still said "private", so the pair is refused (E0004): drop the
prefix to publish the method, or drop the marker to keep it internal.

## See also

- [`../README.md`](../README.md) — the checks this one sits among, and where
  in the schedule each runs
- [`../../language/declarations.md`](../../language/declarations.md) — the
  markers a declaration may carry, and what each rung resolves to
- [`../../errors/codes/types-and-members.md`](../../errors/codes/types-and-members.md)
  — `E0028` (cross-crate item not `pub`) and the rest of the visibility family

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| Struct literal `S { … }` initialising a field that is not visible at the literal | not refused; only writes through an existing value are | `hir_builder/expr/access_grp/access.rs` (`lookup_field`), extended to the literal path |
| Member confidentiality inside the stdlib | not enforced: `is_visible_here` returns `true` for every rung while `is_stdlib_module` is set | `hir_builder/visibility/mod.rs`, once the stdlib's own modules carry markers |
| Constructor visibility | no rung; a constructor reaches no name the ladder governs | would need a `Sight` on constructors in `finish_method_call` |
| `pub(super)` and `pub(in path)` | absent from the grammar | `axle_ast::Visibility` plus the parser, once a nested module hierarchy exists |
