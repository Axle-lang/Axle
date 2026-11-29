# 04 — Compile-time and runtime reflection at zero cost (+ ORM)

> Last review: 2026-11-29

> **Date**: 26 June 2026 · **Sprint**: sprint-10
> **Purpose**: how to offer "the same capabilities as Java/TypeScript" — iterating over fields and methods, reading which annotations carry which fields, reading and writing fields, building ORM objects — **with no runtime cost and no binary bloat**. Pillar introduced in report 02, detailed here.
> **Brief framing**: no language feature delivered this sprint. This report **designs** reflection so that it is a *leaf addition* (one handler + one builtin) once the engine is in place. It proves the "zero cost" property by construction.
> **Status (2026-11-29)**: nothing in this document is built; see the Limits table. The crate `axle_attr` was never created: the annotation engine is `axle_sema_kernel::annotation` (see 02 and 03).

---

## Table of contents

1. Two reflection regimes: static (default) vs dynamic (opt-in)
2. The foundation already present: field order + `__type_id` slot
3. Compile-time reflection: model, API, lowering
4. Opt-in runtime reflection: static table keyed by `__type_id`
5. ORM without `@derive`: building and reading objects generically
6. "Zero cost / zero bloat" guarantees + watchdogs
7. Feature boundary: what is designed vs what is delivered

---

## 1. Two reflection regimes

```
  RÉGIME STATIQUE (défaut, 100 % des cas ORM/sérialisation typés)
  ────────────────────────────────────────────────────────────────
  Le type est connu au site d'appel  → tout est résolu par sema.
  SURFACE = module `std::reflect` importé, appel nu (comme parseI32) :
    use std::reflect::getFields;
    for (f of getFields<User>()) { write(row, f.name, f.get(user)) }
                       │
                       ▼ sema déroule la boucle sur la liste de champs connue
  emit: GEP user, 1 → name ; GEP user, 2 → email ; …   (GEP/load/store directs)
  COÛT RUNTIME : 0. COÛT BINAIRE : exactement le code écrit à la main.

  RÉGIME DYNAMIQUE (opt-in, seulement si un récepteur POLYMORPHE est réfléchi)
  ────────────────────────────────────────────────────────────────
  Le type concret n'est connu qu'au runtime (récepteur derrière un trait).
  SURFACE = même module ; le type statique est un trait-object (dispatch RTTI) :
    fn dump(x : dyn Entity) { for (f of fieldsOf(x)) { … } }
                       │
                       ▼ sema émet une TABLE STATIQUE const, indexée par __type_id
  runtime: tid = load x.__type_id ; row = REFLECT_TABLE[tid] ; itère row.fields
  COÛT RUNTIME : un load + une indexation (uniquement sur ces sites).
  COÛT BINAIRE : une table const par type RÉELLEMENT réfléchi dynamiquement.
```

> The key point: **the static regime covers all typed ORM** (the dominant case). The runtime table is emitted only if code reflects over a type behind an indirection, and then only for the types concerned. This is exactly the "pay for what you use" the brief asks for.

---

## 2. The foundation already present (nothing to invent on the layout side)

The audit (report 01) confirmed two facts **already true in the codebase**, which make static reflection free:

1. **Field placement decided at compile time.**
   Sema assigns each field its slot (`hir_analyses::field_layout` → `HirProgram::field_slots`), and `decl_types.rs::permute` places the LLVM types into those slots. The user index is translated at every access by `ProgramCodegen::phys_field_index`. The compiler therefore knows, for each type, the exact sequence `(name, ty, slot)`. **No layout table is needed** to iterate over the fields: it is compile-time data.

2. **RTTI slot `__type_id : i32` already emitted where it matters.**
   `decl_types.rs::body_field_types`: a **polymorphic** class carries the slot `__type_id : i32` at the head (index 0), "readable through any base- or trait-typed receiver". A class proven monomorphic does not carry it: `ClassFacts::rtti` is then `RttiLayout::Tagless`, stamped by `hir_analyses::rtti_layout`. But that is precisely the class that no polymorphic receiver can reach, and so never a row of the runtime table. The dynamic regime therefore indexes on a tag that already exists for dispatch: we pay no extra byte for the key.

`phys_field_index` (codegen) already composes the header offset and the slot permutation. Reflection reuses this helper as it is.

---

## 3. Compile-time reflection: model, API, lowering

### 3.1 The model (sema, `axle_sema::attr::reflect`)

```rust
// reflect/fields.rs — purely compile-time, no runtime trace
pub struct ReflectField<'h> {
    pub name: &'h str,
    pub ty: &'h HirType,
    pub index: u32,          // physical index (post-__type_id), ready for the GEP
    pub attrs: &'h AttrSet,  // ← the field's annotations (gap C filled)
}

/// Returns the fields of a type IN DECLARATION ORDER (= LLVM order).
pub fn fields_of<'h>(prog: &'h HirProgram, ty: TypeId) -> Vec<ReflectField<'h>>;

/// Methods of the class (FunctionId + name + signature + attrs).
pub fn methods_of<'h>(prog: &'h HirProgram, ty: TypeId) -> Vec<ReflectMethod<'h>>;

/// The attributes of any item (fn / field / class / param).
pub fn attrs_of<'h>(prog: &'h HirProgram, item: ReflectItem) -> &'h AttrSet;
```

> These functions are **only views** over the HIR already built. They allocate nothing durable and emit nothing: they serve the *lowering* of the reflection builtins, and the LSP.

### 3.2 The API surface (designed; delivered in a later feature)

> Idiomatic Axle form: reflection is **not** grafted onto every class (user classes stay bare). It is a **stdlib module `std::reflect`** that one *imports on demand*: exactly the `use` + bare-call mould of `std::text` (`parseI32`, `jsonValidate`…), in `camelCase`. The target type enters through one of the only two doors the model admits: a **generic parameter** `<T>` (monomorphised, like `Box<T>`) or the **static type of an instance** passed as an argument. No type is ever a runtime value.

```axle
use std::reflect::{getFields, fieldsOf, getField};

// (a) generic: type given explicitly, without an instance (the ORM "build a T" case)
for (f of getFields<User>()) {
    print(f.name);                            // "id", "email", …
    if (f.has(@Column)) {                     // which field carries which annotation
        let col : string = f.attr(@Column).arg(0); // read the annotation's argument
    }
}

// (b) instance: type inferred from the static type of the argument (sugar, no generic to write)
for (f of fieldsOf(user)) { write(row, f.name, f.get(user)); }

// (c) named field + read/write: direct GEP; get/set operate on the instance
let v : string = getField<User>("email").get(user);   // → load (GEP user, idx_email)
getField<User>("email").set(user, "x@y.z");           // → store (GEP user, idx_email)
```

> The descriptor `f` carries **instance methods** (`f.name`, `f.has`, `f.attr`, `f.attrOr`, `f.get(obj)`, `f.set(obj, v)`), consistent with `obj.method()`. As everything is resolved for a concrete `T`, these calls unfold into direct accesses (see 3.3).

### 3.3 The lowering (sema → HIR → codegen), fully unrolled

```
  getFields<User>()             ──sema──►  liste statique [F0(id,i64,1), F1(email,Str,2), …]
  for (f of <liste statique>)   ──sema──►  DÉROULEMENT : un corps cloné par champ
  f.get(user)  (dans le corps)  ──sema──►  HirExprKind::Field { index: F_i.index }
                                ──codegen► GEP %user, i32 idx ; load
  f.name                        ──sema──►  HirExprKind::Global(StringId du nom)  (constante inline)
  f.has(@Column)                ──sema──►  bool constant (true/false) → DCE élimine la branche morte
```

The result: the generated code is **identical** to a serialisation written by hand, field by field. The loop `for (f of getFields<User>())` no longer exists in the binary: it is unrolled at compile time. This is the same mechanism as the existing passes `inline_trivial` + `const_fold` + `dce` (already in `hir_passes/`), reused and not reinvented.

---

## 4. Opt-in runtime reflection: static table keyed by `__type_id`

### 4.1 When (and only when) a table is emitted

A runtime table is emitted **only** if sema detects a `fieldsOf(x)` site where `x` has a *statically unresolved* type (polymorphic receiver `dyn Entity`). The resolver then marks the reachable concrete types (via the `subclass_closure` **already computed** by `hir_analyses/dispatch/subclass_closure.rs`) as `reflect_runtime_required`.

```
  Détection (sema)                       Émission (codegen, attr_emit/reflect_table.rs)
  ──────────────────                     ──────────────────────────────────────────────
  fieldsOf(x)  où  x : dyn Entity        const REFLECT_TABLE : [TypeMeta; N] = [
   └─ x type dynamique ?                    /* tid=User  */ TypeMeta { fields: &USER_FIELDS, … },
       └─ oui → closure des sous-types       /* tid=Order */ TypeMeta { fields: &ORDER_FIELDS, … },
           └─ marque {User, Order, …}      ];
              reflect_runtime_required     // USER_FIELDS = &[FieldMeta{name:"id", off:8, attr:…}, …]
```

### 4.2 Shape of the table

```
  TypeMeta  { type_id: i32, name: &str, fields: &[FieldMeta], methods: &[MethodMeta] }
  FieldMeta { name: &str, type_tag: i32, offset: i32, attrs: &[AttrMeta] }
  AttrMeta  { name: &str, args: &[AttrArgMeta] }
```

- **All `const`, all in `.rodata`**: no allocation, no dynamic relocation beyond static pointers. No GC, no managed pointer, no cleanup: consistent with "no memory mess".
- **Indexed by the `__type_id` already loaded** for dispatch: `REFLECT_TABLE[load(x.__type_id)]`.
- **Only types actually reflected dynamically** have a row. The others: zero bytes.

### 4.3 Why it is memory-safe

- The table and its sub-tables are immutable `const` in `.rodata`: their lifetime is the program's.
- No field is *moved*: `offset` is the LLVM offset already frozen by `decl_types`. Reflection *reads* the object's existing data; it creates no copy and no owning view.
- A dynamic `set_field` (if enabled) writes at `(ptr + offset)` with a type-tag check: a typed store, no `unsafe` exposed to the user. `axle_attr` would stay `#![forbid(unsafe_code)]`; the raw store lives runtime-side, already under the existing documented `unsafe` regime.

---

## 5. ORM without `@derive`: building and reading objects generically

The brief's objective: "allow building ORM objects etc. (unless `@derive` is used)". Static reflection answers this entirely, with no derivation macro:

```axle
// generic deserialisation of an SQL row into any type: zero @derive
// on-demand import; the bound `<T: Entity>` reuses the existing trait conformance (E0601)
use std::reflect::getFields;

fn from_row<T: Entity>(row : Row) : T {
    let obj : T = T::uninitialized();         // allocation of T's known (monomorphised) size
    for (f of getFields<T>()) {               // compile-time unrolling (T → concrete type)
        let col : string = f.attrOr(@Column, f.name);   // @Column("x") or default = field name
        f.set(obj, row.get(col));             // GEP + store direct, typed by f.ty
    }
    return obj;
}
```

- `getFields<T>()` is **unrolled by sema**: `from_row<User>` becomes a sequence `row.get("id"); store; row.get("email"); store; …`. Monomorphised, inlined, **identical to hand-written code**.
- `@Column("user_id")` is *read* from the field's `AttrSet`: the information that mechanism (C) made impossible (report 01 §3) is now carried by `HirField.attrs`.
- Symmetrically, `to_row(obj)` iterates `for (f of fieldsOf(obj))` and calls `f.get(obj)`.

> This is exactly Java's ORM reflection (`Field.set/get` + `@Column` annotations), but **entirely resolved at compile time** when the type is known, which is the normal ORM case. No `Class.forName`, no reflection cost.

---

## 6. "Zero cost / zero bloat" guarantees + watchdogs

| Property | Mechanism | Guard |
|---|---|---|
| Static reflection = 0 runtime cost | sema unrolling + direct GEPs + DCE | invariant: no call to `getFields` / `fieldsOf` / `f.get` / `f.set` survives lowering in `-O0` mode |
| No table emitted without dynamic use | detection `reflect_runtime_required` | `tools/watchdogs/check_no_reflect_table_without_use.sh` (planned, not in the tree): grep for an emitted table ⇒ at least one `fieldsOf` site on a `dyn` receiver must exist |
| Free runtime key | reuses the `__type_id` that every polymorphic class already carries | no new hidden field; `decl_types` unchanged |
| No default layout table | offsets known at compile time | the table appears **only** in the dynamic regime |
| No memory mess | `const` tables in `.rodata`, `axle_attr` forbid(unsafe) | `check_no_raw_ptr_outside_unsafe.sh` (existing) covers the dynamic store |
| No binary bloat for non-reflective code | empty `AttrSet` = empty `Vec` = 0 allocations; `stamp` handlers run only on annotated items | measurement: binary size of the `compile_pass` samples unchanged (±0) |

---

## 7. Feature boundary: within the mandate vs outside it

| Element | Scope of the mandate | Justification |
|---|---|---|
| `axle_attr` (AttrSet on fn / field / class) | **within the mandate** | consolidation: carries information that is currently thrown away |
| Re-routing `@link_name` / `@vectorize` / `@unroll` / `@derive` through the engine | **within the mandate (behaviour-preserving)** | no new surface, same behaviour |
| `reflect/{fields,methods,query}` (sema views) | **within the mandate** | read-only queries, serve the LSP and prepare the rest |
| Module surface `std::reflect` (`getFields<T>()`, `fieldsOf(obj)`, `getField<T>(name)`) + `dyn` | **DESIGNED, not enabled** | language feature → respects "no feature this time" |
| Generic gate `getFields<T>()`: depends on the monomorphisation of **generic free functions** | **TO BE VALIDATED** | parseable (`generic_params` exists) but not exercised; safe fallback = facade class `Reflect<T>::fields()` (reuses class monomorphisation, proven like `Box<T>`). The instance gate `fieldsOf(obj)` depends on no generic |
| Opt-in runtime table + `@Entity` / `@Column` | **DESIGNED, not enabled** | idem; becomes a handler plus a builtin once the foundation is laid |

> In other words: the mandate lays **the whole foundation** (data, registry, handlers, reflective views) so that user reflection is, afterwards, *the addition of a handler file and a builtin*, without touching the architecture again. The brief "unlock all of Java's and TypeScript's capabilities" is satisfied *architecturally*; its surface activation is a separate, explicitly bounded feature step.
