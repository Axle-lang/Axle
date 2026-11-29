# Axle — Range Types, Relational Analysis & Multidimensional Iteration

> Last review: 2026-11-29

**Status:** Design proposal; the bounded integer slot `i32<lo..hi>` is in the tree (`.claude/docs/language/types.md`), the relational and multidimensional parts are not  
**Scope:** Primitive types, static analysis, `for` loops, multidimensional iteration, matrices and tensors.

> **Added to the repository on 2026-11-06** (source: `writing-block.md`). The actionable follow-up is the ledger entry `§485` (`features.md`). This document is the plan; the surface below is that of the proposal, **not** that of today's Axle — see the integration note below before reading an example as compilable.

## Integration note on today's surface (2026-11-06)

The body of the document keeps its original syntax. For the implementation, the following correspondences apply:

| Proposal | Axle today |
|---|---|
| `for i in 0..100` | `for (i of 0..100)` — `in` and `step` do not parse |
| `usize` | does not exist (**E0014**); use `u64` (indices and lengths are `i64`) |
| `[i32; 100]` | `i32[100]` (inline static array); `i32[]` for a buffer |
| `let a: i32<0..100>` | **settled in the shipped form (0.24.0)**: `i32<0..100>` is a window, half-open (`0..28` holds `0` through `27`); `i32<0..=27>` is the inclusive spelling (CHANGELOG 0.24.0) |
| `fn f(x : T) -> U` | `fn f(x : T) : U` (the `->` is a proposal from the API review) |
| `Matrix<T, ROWS, COLS>` | requires **dimensional const generics**, absent today |

**Three surface decisions to take before phase 1** (the first is now settled, see the table above):

1. ~~**Bounds vs generics.**~~ `i32<0..100>` parses as `i32` applied to generic arguments. An unambiguous spelling is needed — for example `i32 range 0..100`, `i32[0..100]`, or a `where` — and it must be fixed by a `compile_pass` / `compile_fail`. **Settled**: the window is written `i32<0..28>` (shipped, 0.24.0).
2. **Multidimensional `for`.** `for (x, y) of (0..w, 0..h)` reuses `for…of`; one must decide whether the tuple of ranges is a native iterable (like a range) or a dedicated form. The traversal order must be written in the spec, not left to the codegen.
3. **Const generics.** `Matrix<T, R, C>` and `Tensor<T, …>` require dimension parameters at the type level. Axle has only type generics; this is a prerequisite, not a detail of phase 6.

**What already exists and must not be rewritten**:

- `hir_analyses::bounds` (value-range) and `hir_analyses::relational`: the interval, difference and congruence domains already exist, with bounds elision. Phase 2 is an **extension** of these domains, not a second engine.
- `.claude/audit/proposals/types-and-contracts/refinement-contracts.md`: `@requires` / `@ensures` / `@effect` — the « contracts » half of §4.4.
- `new T[n]` (02de94eb2): the dynamic buffer of phase 6 is already there.
- `for (i of 0..n)`: the interval inference of the loop variable (`loop_bounds_hoist`, `lowering-time bounds`) is already connected.

---

# 1. Objectives

Extend Axle so that the compiler can know and exploit the numeric properties of values, both when they are declared explicitly and when they are deduced during the analysis of the program.

The main objectives:

1. Declare numeric bounds directly in primitive types.
2. Check constraints statically where possible.
3. Insert runtime checks only when they are necessary.
4. Deduce intervals and numeric properties automatically.
5. Propagate this information through operations, functions, conditions and loops.
6. Exploit the guarantees to remove checks and optimise the code.
7. Give `for` loops numeric semantics precise enough to allow advanced optimisations.
8. Introduce a native syntax for multidimensional iteration.
9. Provide `Vector`, `Matrix` and possibly `Tensor` types that exploit static dimensions.

The fundamental principle:

> Any numeric property proved by the compiler must be able to become information usable by the following stages of the pipeline, notably Sema and Codegen.

---

# 2. Bounds directly in primitive types

## 2.1. Syntax

Allow numeric intervals to be declared directly after a primitive type.

```axle
struct Thing {
    pub amount: i32<0..>
    pub multiplier: i16<10..50>
    pub temperature: f32<-20.0..80.0>
}
```

Examples:

```axle
i32<0..100>
i32<10..>
i32<..100>
i32<-50..50>

u64<1024..>
f32<0.0..1.0>
```

The bounds are inclusive.
<!-- superseded: the shipped window is half-open (`i32<0..28>` holds 0 through 27); `..=` is the inclusive spelling (CHANGELOG 0.24.0). -->

| Type | Meaning |
|---|---|
| `i32<0..100>` | Value between 0 and 100 |
| `i32<10..>` | Value greater than or equal to 10 |
| `i32<..100>` | Value less than or equal to 100 |
| `i32<-50..50>` | Value between -50 and 50 |
| `u64<1024..>` | Value greater than or equal to 1024 |

The bounds must be compatible with the domain of the underlying primitive type.

An empty or impossible constraint must be rejected at compile time.

## 2.2. Nature of bounded types

A bounded type represents a primitive type accompanied by a constraint on its values.

For example:

```axle
i32<0..100>
```

remains fundamentally an `i32` integer, with an additional guarantee.

It must not require a wrapper, an allocation or a memory representation different from the primitive's.

The constraint is a property of the type, not an additional data structure.

## 2.3. Assignments and checks

The compiler must check assignments against the guarantees available.

```axle
let amount: i32<0..100> = 50
```

Accepted: the value is known and respects the constraint.

```axle
let amount: i32<0..100> = 150
```

Compile error: the value is known and violates the constraint.

For a value whose interval is unknown:

```axle
fn setAmount(value: i32) {
    let amount: i32<0..100> = value
}
```

The compiler must insert a runtime check.
<!-- superseded: 0.24.0 inserts no runtime check; a store the compiler cannot prove inside the window is refused (E0820). -->

Conceptually:

```axle
if value < 0 || value > 100 {
    // Constraint violation
}
```

The check must use Axle's native error mechanism.

If Sema can prove that the value already respects the constraint, no check must be generated.

## 2.4. Mutability

The guarantees must remain valid after each mutation.

```axle
let mut amount: i32<0..100> = 50

amount = 75 // Valid
amount = 150 // Check or error depending on the available guarantees
```

The compiler must never consider a constraint guaranteed merely because it was true at initialisation.

Mutations, aliases, function calls and indirect writes must be taken into account in the analysis.

---

# 3. Numeric and relational analysis in Sema

Explicitly declared bounds are only one part of the system.

The compiler must also be able to deduce numeric properties without the developer having to declare them.

This analysis must be integrated into Sema and usable by the other stages of the compiler.

## 3.1. Interval analysis

Each expression can be associated with a known interval.

Example:

```axle
let a: i32<10..20> = getValue()
let b: i32<5..10> = getOtherValue()

let result = a + b
```

The compiler can deduce:

```axle
result: i32<15..30>
```

Other examples:

| Expression | Deduced interval |
|---|---|
| `[10..20] + [5..10]` | `[15..30]` |
| `[10..20] - [5..10]` | `[0..15]` |
| `[2..4] * [3..5]` | `[6..20]` |
| `[100..200] / [2..4]` | `[25..100]` |
| `[0..100] + 10` | `[10..110]` |

The calculations must respect the rules of integer or floating-point arithmetic of the language.

In particular the compiler must take into account overflows, divisions by zero, and operations whose results cannot be represented in the underlying type.

## 3.2. Analysis of conditions

Conditions must refine the known intervals.

```axle
fn process(value: i32<0..100>) {
    if value > 50 {
        // value: i32<51..100>
    } else {
        // value: i32<0..50>
    }
}
```

Another example:

```axle
if value >= 10 && value <= 20 {
    // value: i32<10..20>
}
```

These guarantees are local to the branch and must be invalidated or re-evaluated when the values may be modified.

## 3.3. Analysis of congruences and multiples

Intervals are not enough to represent all numeric properties.

Sema must also be able to know divisibility properties.

Example:

```axle
let value: i32<multiple_of(8)>
```

This property means that the value is divisible by 8.

Other properties:

```axle
i32<multiple_of(2)>  // Always even
i32<multiple_of(4)>
i32<multiple_of(16)>
```

Propagation examples:

```axle
let a: i32<multiple_of(8)>
let b = a / 2
```

The compiler can deduce:

```axle
b: i32<multiple_of(4)>
```

Another example:

```axle
let a: i32<multiple_of(4)>
let b: i32<multiple_of(8)>

let result = a + b
```

Result:

```axle
result: i32<multiple_of(4)>
```

The analysis must also exploit parity properties, binary masks and bitwise operations.

The syntax `multiple_of(...)` is a proposed notation for expressing this property. It may be adapted to the final syntax of Axle's constraints.

## 3.4. Relational properties

Sema must not analyse each variable independently only.

It must be able to keep certain relations between several values.

Example:

```axle
let width: usize
let height: usize

let index = y * width + x
```

If the compiler knows:

```axle
0 <= x < width
0 <= y < height
```

it can prove that:

```axle
index < width * height
```

Provided that the calculation itself does not overflow.

This information makes it possible in particular to prove the validity of a memory access.

The interesting properties include:

- Equality and inequality between variables.
- Order relations.
- Affine relations.
- Comparisons with constants.
- Dependencies between dimensions and indices.
- Relations between a variable and a loop counter.

## 3.5. Recommended analysis domains

The numeric analysis can progressively combine several abstract domains:

| Domain | Use |
|---|---|
| Intervals | Minima and maxima |
| Congruences | Multiples, parity, divisibility |
| Affine relations | Relations between variables |
| Constants | Constant propagation |
| Bitwise properties | Alignment and masks |
| Induction | Loop invariants |

It is not necessary to start with a full SMT solver.

A combination of intervals, congruences and affine relations already brings a large part of the sought benefits.

---

# 4. Propagation of guarantees between functions

Numeric properties must be able to cross function boundaries.

Without this, optimisations remain limited to the body of a single function.

## 4.1. Constrained parameters

```axle
fn calculate(value: i32<0..100>) -> i32<0..200> {
    return value * 2
}
```

The compiler knows the guarantees at the entry and can deduce those of the output.

## 4.2. Functions with unconstrained parameters

```axle
fn calculate(value: i32) -> i32 {
    return value * 2
}
```

If a function calls `calculate` with a value whose interval is known, the compiler can exploit this information when analysing the call site.

## 4.3. Function summaries

For functions compiled separately, the compiler must be able to keep exploitable information.

Conceptual example:

```axle
fn calculate(value: i32<0..100>) -> i32<0..200>
```

The function summary may contain:

- The constraints of the parameters.
- The constraints of the result.
- The relations between parameters and result.
- The relevant effects and mutations.
- The conditions needed to guarantee the result.

This information must be serialisable into the metadata of modules or libraries.

It allows the compiler to exploit the guarantees even without having the source body of the function.

## 4.4. Contracts

The `requires` and `ensures` mechanisms, if they are retained in Axle, can complement the guarantees expressed by the types.

Example:

```axle
fn divide(a: i32, b: i32) -> i32
    requires b != 0
{
    return a / b
}
```

A contract must be considered a verifiable guarantee, and not as a simple indication intended for the developer.

The compiler must distinguish proven properties, those guaranteed by contract, and those that remain unknown.

---

# 5. Bounds and ranges in `for` loops

Loops are a particularly interesting ground for exploiting numeric information.

## 5.1. Basic syntax

```axle
for i in 0..100 {
    process(i)
}
```

The variable `i` has a known interval during the iteration.

With an explicit step:

```axle
for i in 0..100 step 2 {
    process(i)
}
```

Descending loop:

```axle
for i in 100..0 step -1 {
    process(i)
}
```

The exact rules of the final bound must be defined without ambiguity.

Recommendation: keep the convention of half-open ranges, with an excluded end bound.

Thus:

```axle
for i in 0..100
```

iterates over the values from 0 to 99.

And:

```axle
for i in 100..0 step -1
```

iterates over the values from 100 to 1.
<!-- note: the shipped range is half-open, so this recommendation is in force. -->

The step must be non-zero. A negative step must be compatible with the direction of progression of the loop.

## 5.2. Interval inference

The compiler must know the properties of the iteration variable.

```axle
for i in 0..100 {
    // i: i32<0..99>
}
```

With a step of 2:

```axle
for i in 0..100 step 2 {
    // i: i32<0..98>
    // i is always even
}
```

With a step of 4:

```axle
for i in 0..100 step 4 {
    // i: i32<0..96>
    // i is a multiple of 4
}
```

The concrete numeric type of the index must be chosen according to the typing and literal-resolution rules of Axle.

What matters is that Sema knows the effective guarantees of the variable.

## 5.3. Inference of the number of iterations

The available information also makes it possible to compute the number of iterations when the bounds and the step are known.

Example:

```axle
for i in 0..100 step 2 {
    process(i)
}
```

Number of iterations: 50.

This information can serve to:

- Unroll small loops.
- Estimate the cost of a loop.
- Optimise allocations.
- Size buffers.
- Simplify calculations.
- Prepare vector transformations.

## 5.4. Checks and elision of bounds checks

Example:

```axle
let data: [i32; 100]

for i in 0..100 {
    process(data[i])
}
```

Sema can prove that `i` stays within the limits of the array.

Codegen can therefore remove the bounds check on each access.

Same principle:

```axle
for i in 0..100 step 2 {
    process(data[i])
}
```

The index is always between 0 and 98.

No additional check is needed if the guarantees on the size of the array are themselves proved.

## 5.5. Loop invariants

Sema must be able to determine certain properties that remain true during all the iterations.

Example:

```axle
for i in 0..width {
    let index = y * width + i
    process(data[index])
}
```

If:

```axle
0 <= y < height
```

and `data` has exactly `width * height` elements, the compiler can prove that the access is valid.

Invariants must be propagated across iterations, taking into account mutations and any effects of calls.

## 5.6. Additional optimisations

The information of loops can unlock:

- Removal of bounds checks.
- Detection of loops without overflow.
- Simplification of conditions.
- Loop unrolling.
- Loop interchange.
- Loop fusion.
- SIMD vectorisation.
- Optimisation of memory accesses.
- Detection of contiguous traversals.
- Estimation of the number of iterations.

Warning: knowing the range of a loop is not enough to prove that it is vectorisable.

The compiler must also analyse the memory dependencies, the aliases and the effects of the operations executed in the body of the loop.

---

# 6. Multidimensional loops

Axle must be able to express multidimensional iteration without forcing the developer to write several nested loops.

## 6.1. Syntax

```axle
for (x, y) in (0..width, 0..height) {
    process(data[y * width + x])
}
```

In three dimensions:

```axle
for (x, y, z) in (0..width, 0..height, 0..depth) {
    process(data[z * width * height + y * width + x])
}
```

The principle is that of the Cartesian product of the ranges.

All the possible combinations of the coordinates are traversed.

## 6.2. Conceptual equivalent

The loop:

```axle
for (x, y) in (0..width, 0..height) {
    process(x, y)
}
```

is conceptually equivalent to:

```axle
for y in 0..height {
    for x in 0..width {
        process(x, y)
    }
}
```

Multidimensional syntax avoids multiplying the levels of indentation and gives the compiler an explicit representation of the dimensions of the iteration.

## 6.3. Traversal order

The order must be defined by the language, not left to the implementation.

For a row-major storage:

- `x` represents the column.
- `y` represents the row.
- `x` varies the fastest.
- `y` varies after `x` is exhausted.

Thus:

```axle
for (x, y) in (0..width, 0..height)
```

is equivalent to an outer `y` loop and an inner `x` loop.

This is consistent with the memory access:

```axle
data[y * width + x]
```

The last storage axis must be the most contiguous.

For a three-dimensional traversal:

```axle
data[z * width * height + y * width + x]
```

`x` varies the fastest, then `y`, then `z`.

## 6.4. Independent steps per dimension

Each dimension must be able to define its own step.

Example:

```axle
for (x, y) in (
    0..width step 2,
    0..height step 4
) {
    process(x, y)
}
```

This makes it possible to traverse a grid with a different sampling along each axis.

The compiler can deduce the intervals and the divisibility properties of each coordinate.

## 6.5. Inference of indices

For:

```axle
for (x, y) in (0..width, 0..height) {
    process(data[y * width + x])
}
```

Sema knows:

```axle
0 <= x < width
0 <= y < height
```

It can then use these relations to prove the validity of the accesses.

This analysis must be relational enough to understand that the indices depend on the dimensions of the structure, and not simply on independent constants.

## 6.6. Multidimensional optimisations

Multidimensional loops give the compiler more visibility on the structure of the traversal.

Possible optimisations:

- Loop interchange.
- Tiling / blocking.
- Cache locality.
- SIMD on the contiguous axis.
- Unrolling.
- Loop fusion.
- Reorganisation of the traversal.
- Pre-computation of strides.
- Elimination of redundant index calculations.
- Parallelisation when dependencies allow it.

The compiler must respect the observable order of operations and the memory dependencies.

A transformation must not modify the semantics of the program.

---

# 7. Vector, Matrix and Tensor types

Multidimensional iteration becomes even more interesting when it can apply directly to structures that expose their dimensions.

Axle should offer a family of multidimensional numeric types.

## 7.1. Vector

A vector represents a one-dimensional collection.

Examples:

```axle
Vector<f32, 3>
Vector<i32, 1024>
Vector<f64, 16>
```

The dimensional parameter is known at compile time.

A dynamic vector may also be represented with a dimension determined at run time, according to the design retained for Axle containers.

## 7.2. Matrix

A matrix represents a two-dimensional collection.

Proposed syntax:

```axle
Matrix<f32, 4, 4>
Matrix<i32, 1024, 1024>
Matrix<f64, 3, 5>
```

The parameters represent:

```axle
Matrix<T, ROWS, COLS>
```

The static dimensions allow the compiler to know the size of the structure and to check certain operations at compile time.

Example:

```axle
let matrix: Matrix<f32, 3, 3>
```

For a dynamic matrix, the dimensions are determined at run time:

```axle
let matrix = Matrix<f32>(width, height)
```

The static representation and the dynamic representation must be consistent in their API.

One must avoid creating two incompatible concepts simply because the dimensions are not known at the same moment.

## 7.3. Initialisation

Example with static dimensions:

```axle
let matrix = Matrix<f32, 3, 3>([
    [1.0, 2.0, 3.0],
    [4.0, 5.0, 6.0],
    [7.0, 8.0, 9.0]
])
```

Dynamic example:

```axle
let matrix = Matrix<f32>(width, height)
```

The initialisation rules must guarantee that the storage matches the announced dimensions.

## 7.4. Access to elements

Recommended convention for Axle: use geometric coordinates.

```axle
matrix[x, y]
```

With:

- `x`: column.
- `y`: row.

For a row-major storage:

```axle
offset = y * width + x
```

This convention is consistent with images, textures, grids and voxels.

One must not mix this convention with a mathematical convention where one systematically writes `[row, column]`.

The documentation must be explicit on this point.

## 7.5. Direct iteration over a matrix

The multidimensional syntax must also work directly on the structures that expose a two-dimensional iteration.

```axle
for (x, y) in matrix {
    process(matrix[x, y])
}
```

The compiler then knows:

- The dimensions of the matrix.
- The limits of each coordinate.
- The memory layout.
- The strides.
- The traversal order.

For a static matrix:

```axle
let matrix: Matrix<f32, 4, 4>

for (x, y) in matrix {
    // x: 0..4
    // y: 0..4
}
```

The compiler can determine exactly the number of iterations.

For a dynamic matrix, the limits are known at run time, but the same guarantees can be exploited after analysis.

## 7.6. MatrixView

It is important not to limit matrices to contiguous memory blocks.

A non-owning view type must be provided:

```axle
MatrixView<f32>
```

Example:

```axle
let view = matrix.view(100..500, 200..600)

for (x, y) in view {
    process(view[x, y])
}
```

A view must be able to represent:

- A sub-matrix.
- A slice.
- A transposition.
- Non-contiguous storage.
- Custom strides.

A view must keep the information needed to access the data correctly:

- Base pointer.
- Dimensions.
- Strides.
- Guarantees of lifetime and memory access.

One must not assume that a matrix is always contiguous merely because it has two dimensions.

## 7.7. Tensor

The same principle can be extended to tensors.

Examples:

```axle
Tensor<f32, 3, 4, 5>
Tensor<f32, 128, 128, 64>
```

A three-dimensional iteration:

```axle
for (x, y, z) in tensor {
    process(tensor[x, y, z])
}
```

The API and the behaviour of the dimensions must remain consistent with `Vector` and `Matrix`.

It is not necessary to develop immediately all the mathematical operations on tensors.

---

# 8. Checks and memory guarantees

Numeric information must be able to contribute to memory safety.

Example:

```axle
let matrix: Matrix<f32, 100, 100>

for (x, y) in matrix {
    matrix[x, y] = 1.0
}
```

The compiler knows the dimensions and the bounds of the indices.

It can therefore prove the validity of the accesses.

Other examples:

```axle
let width: usize<1..>
let height: usize<1..>

let size = width * height
```

Sema knows that the dimensions are strictly positive.

It can exploit this property to simplify the checks that depend on these dimensions.

However, it cannot assume that `width * height` is always representable in `usize`.

The size computation operations must keep their guarantees of absence of overflow.

The memory optimisations must always take into account:

- Aliases.
- Indirect mutations.
- Views.
- Strides.
- Concurrent accesses.
- Function calls with effects.

A numeric bound does not by itself constitute a proof of absence of memory conflict.

---

# 9. Compiler architecture

These features must be designed as a coherent whole, and not as several isolated optimisations.

## 9.1. Type System

Responsibilities:

- Representation of bounded types.
- Validation of constraints.
- Compatibility between primitive types and constrained types.
- Checking of assignments.
- Resolution of static dimensions.
- Representation of declared numeric properties.

Example:

```axle
i32<0..100>
```

The type system knows the constraint.

## 9.2. Sema — Numeric / Relational Analysis

Responsibilities:

- Propagation of intervals.
- Analysis of congruences.
- Constant propagation.
- Analysis of conditions.
- Relations between variables.
- Detection of possible overflows.
- Analysis of loop invariants.
- Analysis of dimensions and indices.
- Function summaries.
- Elimination of proved, unnecessary checks.

Sema must provide structured information to the other parts of the compiler.

## 9.3. Sema — Loop Analysis

Responsibilities:

- Analysis of ranges.
- Analysis of steps.
- Inference of the intervals of indices.
- Computation of the number of iterations.
- Detection of invariants.
- Detection of safe memory accesses.
- Analysis of dependencies.
- Identification of contiguous axes.

Multidimensional loops must have an explicit representation in the HIR or in a suitable intermediate representation.

One must not merely transform them prematurely into nested loops, losing the information on their multidimensional structure.

## 9.4. Codegen

Responsibilities:

- Generation of the necessary runtime checks.
- Removal of proved, unnecessary checks.
- Exploitation of constants and intervals.
- Generation of loops.
- Vectorisation.
- Unrolling.
- Memory optimisations.
- Exploitation of static dimensions.

Codegen must not re-implement its own numeric analysis logic.

It consumes the guarantees produced by Sema.

---

# 10. Global examples

## Example A — Constrained type and propagation

```axle
fn calculate(value: i32<0..100>) -> i32<0..200> {
    return value * 2
}

fn main() {
    let value: i32<10..50> = getValue()
    let result = calculate(value)

    // result: i32<20..100>
}
```

The property of the parameter is propagated to the result.

## Example B — Bounds checks removed

```axle
fn process(data: [i32; 100]) {
    for i in 0..100 {
        processValue(data[i])
    }
}
```

Sema proves that each access is valid.

Codegen does not need to generate a bounds check on each iteration.

## Example C — Divisibility and alignment

```axle
fn process(size: usize<multiple_of(16)>) {
    let half = size / 2

    // half is a multiple of 8
}
```

The compiler can exploit the guarantees of divisibility for certain optimisations.

A divisibility property must however not be automatically confused with a guarantee of alignment of a pointer.

## Example D — Image traversal

```axle
fn invert(image: Matrix<u8, 1920, 1080>) {
    for (x, y) in image {
        image[x, y] = 255 - image[x, y]
    }
}
```

The compiler knows the dimensions, the limits of the indices and the traversal order.

It can consider a vectorisation on the `x` axis, which is contiguous in row-major.

## Example E — 3D traversal

```axle
fn processVolume(
    volume: Tensor<f32, 128, 128, 64>
) {
    for (x, y, z) in volume {
        process(volume[x, y, z])
    }
}
```

The total number of iterations is known at compile time.

The indices are bounded and the layout makes it possible to determine the strides.

## Example F — Traversal with sampling

```axle
for (x, y) in (
    0..width step 2,
    0..height step 2
) {
    process(data[y * width + x])
}
```

The traversal skips one coordinate out of two in both dimensions.

Sema knows the parity properties and the intervals of the indices.

---

# 11. Recommended implementation order

One must avoid developing simultaneously all the analysis domains and all the multidimensional structures.

An incremental progression will make it possible to validate each layer.

## Phase 1 — Range Types (shipped)

**Expected result:** numeric types can express and guarantee intervals.
<!-- status: shipped in 0.24.0 as bounded integers and ranges (CHANGELOG 0.24.0). Syntax, validation, constant checks, propagation and check elimination are in the shipped form; runtime checks are superseded by compile-time proof with E0820 (see §2.3). -->

## Phase 2 — Numeric Analysis

- Intervals on arithmetic operations.
- Refinement of intervals in branches.
- Handling of mutations.
- Handling of overflows.
- Congruences and multiples.
- Parity properties.
- First relations between variables.

**Expected result:** the compiler deduces numeric properties without systematic annotations.

## Phase 3 — Interprocedural Analysis

- Function summaries.
- Propagation of guarantees between calls.
- Inter-module metadata.
- Exploitation of contracts.
- Handling of guarantees invalidated by effects and mutations.

**Expected result:** properties no longer stop at function boundaries.

## Phase 4 — Loop Analysis

- Ranges in `for`.
- Positive and negative steps.
- Inference of the intervals of indices.
- Congruences of indices.
- Computation of the number of iterations.
- Loop invariants.
- Removal of bounds checks.
- First loop optimisations.

**Expected result:** Sema truly understands the numeric properties of loops.

## Phase 5 — Multidimensional For

- Cartesian product of ranges.
- Several dimensions.
- Independent steps.
- Deterministic traversal order.
- Multidimensional representation in the HIR.
- Analysis of indices and strides.

**Expected result:** multidimensional loops are native and optimisable.

## Phase 6 — Multidimensional Types

- `Vector<T, N>`.
- `Matrix<T, ROWS, COLS>`.
- Static and dynamic dimensions.
- Indexed accesses.
- Native iteration.
- `MatrixView<T>`.
- Support of strides.
- First dimensionally safe operations.

**Expected result:** multidimensional structures expose their properties to the compiler.

## Phase 7 — Advanced Optimizations

- Loop interchange.
- Loop tiling.
- Loop fusion.
- SIMD.
- Unrolling.
- Optimisation of memory accesses.
- Optimisation of matrices and tensors.
- Parallelisation when dependencies allow it.

**Expected result:** the compiler exploits the numeric guarantees to produce faster code.

---

# 12. Design rules to preserve

These features must respect several fundamental principles.

### 1. No useless runtime cost

A statically proved guarantee must not generate a runtime check.

### 2. No invented guarantee

An unknown property must never be considered true merely because it is probable.

### 3. No duplication of logic

The Type System, Sema and Codegen must share a coherent representation of the guarantees.

### 4. Take effects seriously

A mutation, an alias or a function call can invalidate a property previously known.

### 5. Determinism

The traversal order of multidimensional loops must be defined by the language.

### 6. No hidden complexity

The optimisations must never silently modify the observable semantics of the program.

### 7. Compatible static and dynamic dimensions

Both must share a coherent API, without creating unnecessary multiplication of types.

### 8. No blind vectorisation

Bounds and steps provide useful information, but memory dependencies and effects must also be analysed.

---

# 13. Final vision

The goal is to make numeric information a central element of the analysis of the Axle compiler.

A developer must be able to express simply:

```axle
struct Image {
    pub width: usize<1..>
    pub height: usize<1..>
    pub pixels: Matrix<u8>
}
```

Then write:

```axle
for (x, y) in image.pixels {
    image.pixels[x, y] = transform(image.pixels[x, y])
}
```

Without having to handle manually each bounds check, each index calculation or each detail of the memory traversal.

The compiler must be able to understand:

- Which values can exist.
- Which values cannot exist.
- Which properties follow from the operations.
- Which properties are guaranteed by the functions.
- Which values are possible in each branch.
- How the indices evolve in a loop.
- How the dimensions structure a memory traversal.
- Which checks are really necessary.
- Which transformations are safe.

**The result sought:** a language in which the guarantees expressed by the program become directly exploitable by the compiler, as much for safety as for performance.

Ranges are therefore not only a typing feature. They constitute the first layer of a true numeric and relational analysis system, capable of feeding the compiler's optimisations at every level.
