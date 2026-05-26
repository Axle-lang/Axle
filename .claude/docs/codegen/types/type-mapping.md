# Type mapping — `HirType` → `BasicTypeEnum`

`hir_codegen/types.rs::HirTypeMapper` — the only place that turns `HirType` into a `BasicTypeEnum<'ctx>`.

## Mapping

| HirType | LLVM BasicTypeEnum |
|---|---|
| `I8` / `I16` / `I32` / `I64` | `IntType` (8/16/32/64) |
| `F32` / `F64` | `FloatType` |
| `Bool` | `IntType(i1)` |
| `Char` | `IntType(i32)` (codepoint) |
| `String` | opaque `PointerType` |
| `Unit` | (return only — no representation) |
| `HeapOwned<T>` / `HeapShared<T>` / `Borrow<T>` / `ArenaRef<T>` | opaque `PointerType` |
| `Nullable<T>` | shares `T`'s representation |
| `Array { elem, size: Static(N) }` | `[N x T]` |
| `Array { elem, size: Dynamic }` | opaque `PointerType` (ptr to header + data) |
| `Tuple([T1, T2, ...])` | anonymous `StructType` |
| `User(TypeId)` | registered `StructType` (Pass 0) |
| `Range<T>` | anonymous `{ T start, T end, i1 inclusive }` `StructType` |
| `Future<T>` | `IntType(i64)` (handle ID) |
| `AsyncFuture<T>` | `IntType(i64)` (distinct symbol from `Future<T>`) |
| `Function(sig)` | opaque `PointerType` (fn-pointer carrier) |
| `Error` | raises `CodegenError::Internal` — sema must replace `Error` placeholders before codegen runs |
| `Vec { elem, lanes }` | `<lanes x elem>` (SIMD) |
| `TypeParam(_)` | placeholder `i8` (template body) |

## Pass 0 declare types

User struct/class types are declared in **topological order** at Pass 0 (`decl_types::declare_all`). `struct A { b: B }` resolves `B` before `A`'s body emits.

## Caching

`HashMap<HirType, BasicTypeEnum>` cache to avoid re-walking complex types.

## See also

- [`naming.md`](naming.md) — qualify / ctor_of / dtor_of
- [`labels.md`](labels.md) — LLVM labels
