# Field visibility — the ladder, and the one place it is enforced

Which code may read or write a field, how the answer is computed, and
where the rule is applied so that no call site can forget it.

## The ladder

Five rungs. Four name a **place**, nested, so each admits everything the
one before it did; the fifth names a **set of types**.

| `axle_ast::Visibility` | marker | admits |
|---|---|---|
| `Private` | *(none)* | the declaring class — for a `struct`, the declaring file |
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

A `class` hides its state behind its methods, so an unmarked class field
is the class's own. A `struct` *is* its state — it declares nothing else
— so hiding its fields from the code that declared it would leave
`Vec2 { x, y }` unreadable in the file that wrote it.

`type_def::struct_field_visibility` resolves that when the declaration is
lowered, so what reaches the check is the resolved rung and the check has
no second question to ask. Resolving it at the parser instead would put
`pub(file)` into `axle fmt`'s output on every struct field, rewriting a
source its author never wrote.

## The module key

[`ModuleKey`](../../../../crates/2-sema/axle_sema/src/hir_builder/module_key.rs)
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
user code. `contains_local_type_id` was that leak: a stdlib class with no
type parameters was registered in the local name table exactly like a
user declaration, and `sb.cap = 999999` on a `StringBuilder` compiled
clean. Guarded by `compile_fail/classes/private_field_stdlib_class_write`
and its generic sibling.

`ctx.current_module` is set at one place — `declaration_visitor`'s walk,
the seam both the registration pass and the lowering pass cross. Not from
the expression's span: a trait's default body and a `when` method are
grafted onto classes declared in other files.

## Where the check lives

In `lookup_field`
([`expr/access_grp/access.rs`](../../../../crates/2-sema/axle_sema/src/hir_builder/expr/access_grp/access.rs)),
the one function every path to a field's index goes through — a read, a
write, `obj?.field`, a destructuring pattern. It was three call sites
before, and `obj?.field` and destructuring were the two that had forgotten
it. A check a caller can forget is a check that will be forgotten.

A refused field still resolves: lowering continues on the index it found,
so one access yields one diagnostic rather than a cascade.

## `declared_by`, not the class the layout belongs to

`FieldLayoutEntry` carries `declared_by: Option<TypeId>` — the class that
**wrote** the field. A flattened layout carries a base's fields, and
inheriting one does not grant the subclass a reach its author never gave.
It is also the class E0004 names, so the reader is sent to the
declaration they must actually widen. `None` on a synthesised entry,
which no user source can reach.

## The stdlib short-circuit

`ctx.is_stdlib_module` returns `true` for every rung. It is set only when
the *source being compiled* is a stdlib module, so it grants user code
nothing — and it is what lets the stdlib's own 44 files, which declare no
marker at all, keep compiling. The cost is stated rather than hidden:
there is no field confidentiality **inside** the stdlib. Ledger entry, not
silence.

## E0004

The message names the field, the class that declared it, the rung, and
who that rung admits; the hint names the markers that widen it. Built by
`SemanticError::field_not_visible`
([`error/msg/access.rs`](../../../../crates/2-sema/axle_sema/src/error/msg/access.rs)).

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
- **Methods** carry no visibility of their own. `__`-prefixed names are a
  reserved namespace with three other jobs (collision refusal, builtin
  dispatch key, ABI symbol name), and E0519 rides on it.
- No `pub(super)` / `pub(in path)`: Axle has no nested module hierarchy
  to address.
