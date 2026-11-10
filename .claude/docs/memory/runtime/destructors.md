# Destructors, `defer`, RAII

**What.** Three mechanisms that run cleanup code at a known point, with no GC:
destructors (`drop()`), which run when an object's last owner lets go; `defer`,
a statement that runs at the exit of its block; and RAII, which ties a resource's
release to its owner's scope.

**Why.** A GC would pause at unpredictable points, and a program that holds a
file, a socket or a lock needs the release at a known point. The compiler
therefore inserts every release at each exit edge of a scope.

**How.** Sema decides which bindings owe a release and what kind of release each
one owes. It stamps the decision on the HIR. `hir_passes::drop_insertion` places
the release statements, and codegen transcribes them. The sections below cover
destructors first, then `defer`, then the exit chain and the exception paths.

## Destructors

A class with a `drop()` member compiles to a synthetic `ClassName::__dtor(self)`
function, mangled by `axle_hir::naming::dtor_of`. `drop()` takes no parameters.

**An explicit `drop()` body owns the cleanup of its own class's heap fields.**
`synth_dtor` does not append per-field cleanup to it; only the base-destructor
chain call is appended as the tail, so an ancestor `drop()` still runs (see
below). A heap field the explicit body forgets to release is therefore leaked,
not auto-freed: the synthesised per-field cleanup exists only for classes with
**no** `drop()`.

A non-generic **stdlib** class that declares `drop()` (the `FILE*`-backed io
classes) reaches a user program as an extern `Destructor` bound to the body
compiled into `stdlib.bc` (`HirClassExport::has_destructor`); `synth_dtor` sees
the class as having an explicit destructor and adds none, so an object holding
one in a field closes it at teardown.

### Synthesised destructors

A class that **owns heap fields** (`T[]`, `Shared<U>`, `HeapOwned<U>`,
`Weak<U>`) but declares no `drop()` gets one synthesised by
`hir_builder::synth_dtor` — a `Destructor`-kind `HirFunction` that frees
each owned field, in **reverse declaration order** (LIFO, mirroring
scope-exit cleanup), then chains to the base dtor.
`field_cleanup::owned_field_cleanup` maps each owned field to its release
shape: a dynamic `T[]` → `FreeArray`, a `Shared<U>` → `RefcountDec`, a
`Weak<U>` → `WeakDec`, and a single-object `HeapOwned<class>` →
`FieldCleanup::DropObject` — a `DropOwnedObject { nullable: true }` that
invokes the field class's own `__dtor` when it has one, then frees the block. A
plain null-safe `Free` is reached only when the pointee is **not a class** (a
`HeapOwned<i64>` field).

The payload is the class of the *object*, not the presence of a destructor: it
is `Some` whenever the pointee is a class, POD or not. Those are two questions,
and the field answers the first — a release site that needs a size, a layout or
a tier reads it from the class, while whether a destructor runs is asked of the
member registry. Both answers reach the same emitted release for a class with
no destructor, so nothing observable rests on the distinction; it is stated
because a field carrying the *second* question under the name of the first
hands a release site the wrong fact on the axis where wrong is a mismatched
free. The `nullable: true` guard runs
the dtor+free behind `ptr != null`: a `HeapOwned<T>` field whose
constructor left it unset is zero-initialised to null by `zero_init` when
`ctor_inits_all` is false, so an unguarded `<T>::__dtor(null)` would
dereference null; the guard is a no-op on a genuinely-set field.

**A `T[]` field of owned objects is walked only while nothing else can hold a
slot's object.** `synth_dtor/shared_slots.rs` lists the fields some element
store fills with a value that is not a unique owner — an allocation, a `null`, a
clean temp, or an `own` parameter read once. `self.b[0] = self.a[0]` lists `b`:
its destructor frees the buffer and abandons the objects, so `a` alone releases
the shared one. The failure it avoids is a double `__dtor` and `free` with no
`unsafe` in the program; the direction it errs is a leak. A store through a local
alias of the buffer names no field and is not seen.

**Every field release the synthesiser emits skips a null slot, and that is
load-bearing rather than incidental.** `FreeArray` guards on the buffer pointer,
`DropOwnedObject { nullable: true }` on the object, a class-less `HeapOwned`
field is a plain `libc::free`, and the refcount / weak decrements carry
`PointerNullability::MaybeNull`.

The reason is `zero_init`: an instance whose constructor does not write every
field is zeroed, and a class with **no** constructor writes none — so a field
typed `Shared<T>`, which is non-nullable, holds a null at teardown. The type
cannot say this, which is why the verdict is stamped on the `RefcountInc` /
`RefcountDec` node by sema rather than derived from `HirType` at the emit site.
The load feeding such a release must also drop its `!nonnull`
(`hir_analyses::abi::load_abi_attrs`): a `!nonnull` load that a redundancy pass then
feeds the zero-init store makes the whole path undefined, and LLVM answers by
deleting the function.

It is also what lets a release written by hand tell the destructor it already
happened: a destructor is written once per **class** and cannot know that one
instance's field was freed, so `drop bx.data` **clears** `bx.data`, and the
teardown finds nothing left to release (`drop_insertion::bindings::explicit_free`). The
place is found by identity, not by how the free was spelled — `drop bx.data` and
`let a = bx.data; drop a;` reach one backing, and the release ledger is what
says so.

A new `FieldCleanup` variant therefore carries its null-skip, or it is not one.

### An explicit `drop`

`drop x;` ends the value's life with the release its scope exit would have
taken. A **local** operand gets that very statement from
`Walker::mk_dec_stmt` — a buffer plan's `DropArray`, an owning-element array's
`FreeArray` with its slot walk, an object's `DropOwnedObject` — so a hand
release and an implicit one cannot drift. The one difference is the null guard: a
scope-owned local is never null, but a local a `drop` names may have been bound
from a slot nothing wrote, so a hand release of an object local always runs under
the guard (`HirStmt::guarded_against_null`). Any other operand is released by its
type: an owned object (class or trait) runs its destructor then goes back, under
a null guard because a projection may already be emptied; a dynamic `T[]` field
or a raw `ptr<T>` keeps the bare `Free`.

**A nullable local owns what it holds while it is not null.** `T[] | null` and
`T | null` register their scope-exit release like the plain type, but under a
guard that skips a null: `FreeArray` for an array (never the plan-driven
`DropArray`, which frees `ptr - header` unconditionally), a nullable
`DropOwnedObject` for an object. A store of `null` into one is a reclaim site
like any reassignment of an owned local (`local_reclaim`): the superseded value
is released before the store, and `null` is the definition that takes no value
and disqualifies nothing. That is how a release on one path is written, and why
`drop` of a nullable operand is refused (E0001, `drop_of_nullable`): the type is
the contract that the variable may be empty, so emptying it is an assignment.
`is_fresh_owned_alloc` looks through the widening cast a nullable initialiser
carries, since the cast changes the type and not the storage.

A nullable **field** is the same contract. `owned_field_cleanup` classifies
`T[] | null` and `T | null` over an owned object as the payload, so the
synthesised destructor releases it (every field release skips a null already),
and `is_safe_move_in` counts a store of `null` as moving in nothing, so
`self.buf = null` releases the buffer it empties.

What the statement may name is decided before it reaches here. The escape
analyses file the operand as an **escape**, so the allocation it names is a heap
one — a stack slot or an arena bump pointer is not something the allocator can
take back. The type gate (`HirType::is_freeable`) refuses an arena reference
and a static `T[N]`, and a field read out of a `Shared<T>` / `Weak<T>` payload
(`HirExpr::is_projected_out_of_refcounted`), which the block's own teardown
releases. In the flow lattice a dropped field becomes a **place** in the
`Dropped` state, so a later read through the container is E0506, and the right
to release is the root's: a field of a borrowed parameter is E0514.

**Slots.** `drop a[i]` releases an element through the same operand-type rule,
then empties the slot with a store of `null` (`explicit_free::clear_freed_slot`)
when the access names a slot that can be spelled twice
(`HirIndexExpr::names_a_stable_slot`: a bare array, a literal or bare-local
index). The array's teardown walk releases every non-null slot, so the emptied
one is skipped and its siblings still get the walk — the element disqualifier
clears exactly that shape (`names_a_clearable_slot`), and no other, so the two
cannot disagree about whether the store exists. A second `drop` of an emptied
slot runs under the null guard of an untracked object operand and does nothing.
A constant-index slot is also a lattice place (`BindingKey::Element`): reading
it, or dropping it again, is E0506 until a store refills it; a store through a
variable index forgets every slot state of that array.

**Aliases.** `let a = h.buf;` makes `a` a second name for the field's storage.
`flow::field_aliases` lists the locals bound once to a field place (or to
another such alias) and never re-pointed, and not for a field the body also
stores into — `let old = h.buf; h.buf = fresh; drop old;` releases the storage
the field used to hold. A `drop` through either spelling marks the other dead.
In `drop_insertion`, an alias of a field-reading local joins the field's reader
group, so the clear store is found through any number of hops.

A release cannot be conditional: the release ledger holds one static release per
backing, so a local dropped on some paths only is withheld on all of them and
leaks where the drop did not run. See the ledger entry on conditional release.

The synthesised body's `self` receiver is typed `HirType::heap_owned_class`
(a pointer, like every method), so the `StackDtor` / refcount-drop call
sites pass the object pointer. The pass runs **after** `freeze()` (fresh
`FunctionId`s, no index shift) and **before** any check, because escape /
arena promotion and the drop passes read the destructor registry.

A subclass's layout is flattened (`class B : A` stores
`[A's fields…, B's own…]`), and destruction follows the
derived-before-base chain: every destructor (synthesised or explicit)
releases its class's **own** fields only, then invokes the nearest
ancestor destructor on the same object pointer (a tail
`StackDtor { class: base }` — dtor-only, no free). A subclass with no
owned fields of its own still gets a chain-only destructor when an
ancestor has one, so a base `drop()` body always runs for derived
instances; each inherited field is released by exactly one dtor of the
chain. Codegen keeps invoking a single dtor — the most-derived one —
per teardown site; the chaining lives inside the HIR bodies.

```axle
class Buffer {
    handle : i32;

    drop() {
        close(self.handle);
    }
}
```

Auto-invoked at every scope exit by `hir_passes::drop_insertion` :

- **`HeapShared` binding** → `RefcountDec` ; on `count == 0` the dec branch calls the destructor then `axle_shared_free`.
- **`HeapAlloc` / `NewArray`** → an owned class object is `DropOwnedObject` — the class's `drop()` (when it has one) then `libc::free` at the raw pointer, behind a null guard when the binding is nullable, a classless payload a plain free. A heap-owned class is torn down here directly, never through an enclosing `Shared<T>` wrapper; a `NewArray` buffer takes the tier-correct `FreeArray` / `DropArray` release (the element-walk line below).
- **`StackAlloc` of a user class with `drop()`** → `StackDtor` cleanup kind ; codegen emits a direct `<class>::__dtor(ptr)` at frame pop, no `free` (the alloca is reclaimed by the LLVM frame).
- **`T[]` with refcounted, destructor-bearing, or owned-`string` element type** → element walk before `libc::free(arr)` ; each non-null slot is dec'd, destructed, or `axle_string_free`d individually. See [`../tiers/dynamic-arrays.md`](../tiers/dynamic-arrays.md#element-cleanup-walk).
- **A reassigned `string` accumulator** (`s = s + x`, every value it holds its own, every read a copy) → `StringFree` of the value each store supersedes, emitted after the store so the store may read it, and `StringFree` of the final value at scope exit unless a `return` hands it out (`drop_insertion::reclaim::string_reclaim`). A returned accumulator is the caller's: `returns_owned_string` counts it as an owning producer, by the one predicate both passes read (`hir_analyses::memory::string_accumulator`). A literal it started from is tagged static, and its release is a no-op.

#### What a task is launched with, and what it hands back

A task outlives the statement that launched it, so a launch argument is not a
borrow for the length of a call: the task co-owns a `Shared<T>`, takes over an
owned value — a `string` included — the frame never names again (its worker
runs the release this scope would have run), and leaves a stdlib handle open.
A task whose target may hand back part of an argument takes over none: the
worker would release the argument under the value the task resolved to. The
rule, per argument: [`../../codegen/lowering/concurrency.md`](../../codegen/lowering/concurrency.md#the-task-owns-its-arguments-for-its-whole-run).

The value a task hands back belongs to its consumer only under the proof a
direct call's result is released under (`hir_analyses::memory::launch_result`): the
target returns an object or array it made (`returns_fresh`), a `string` it
minted (`returns_owned_string`), or a `Shared<T>` (one count to the caller); a
target that never hands a value back (it throws or never ends) has nothing to
alias. A target that may return an alias —
`fn child(h : Holder) : Node { return h.n; }` — resolves to an object its
holder still releases, and every release site below refuses it:

| Site | Releases when |
|---|---|
| a `let` bound to an `await` / `.timeout(ms)` (`drop_insertion`, `acquisition`) | the awaited handle is followed to a proven launch within the function — a `spawn`, an `async fn` call, or a local every write of which is one; a handle from a parameter, a field or a call proves nothing |
| an awaited `string` (`ffi_string_ownership`) | the same, or a bodiless `Future<string>` shim |
| the array `await all` produces (`elem_ownership`) | its buffer always; its objects and strings when every child is a proven launch |
| an awaited value handed on to a second task (escape handover) | the same proof as the `let` |
| a value nobody consumes — a handle a `.timeout` gave up on — by the runtime (`HirSpawn::unclaimed_release`) | the target's stamped proof (`thread_result_release`) |
| a child a cancelled join will not hand on (`HirJoinCreate::elem_drop`) | every child is a proven launch (`HirJoinCreate::collected`, stamped by `drop_insertion` on the natural body and read by `join_release`) |

Each refusal is a leak — the value stays with whoever made it, or with nobody —
never a second release.

#### The value a `Thread` entry returns

One release site is not a scope exit. `join()` yields nothing, so no consumer
narrows the value, and the launch thunk releases it on the worker right after
the target returns (`hir_codegen/concurrency/discard.rs`, reading the stamped
`SpawnResult::Discarded`):

| Value | Release |
|---|---|
| an `Owned` object | its class destructor then `libc::free`, behind a null guard (`array_free::emit_dtor_then_free` — the same dtor-then-free path the slot walk and `DropOwnedObject` take — through its `FreeDoor::Detached` door) |
| a `Shared<T>` | `axle_refcount_decrement`, then on the last drop the destructor and `axle_shared_free` |
| a `string` | `axle_string_free` |
| a dynamic `T[]` | the element walk, then the buffer (`HirSpawn::result_release`, `release_one`), behind the exception flag |
| a struct with a destructor | the destructor over a spill of the returned value (same stamp and door), behind the exception flag |
| an owned object the entry took through `own` and handed back | its class destructor then free (`HirSpawn::result_release`, `HandedRelease::Object`), behind the exception flag |

The release is owed only when the entry hands its caller ownership of the
value — `hir_analyses::thread_result_release` reads `returns_fresh_alloc` /
`returns_owned_string` for that — so an entry that echoes a **borrowed**
`string` argument leaves it to the frame that passed it, released once, while
one that took the argument through `own` hands the buffer home and the worker
frees it. An object argument never reaches this question: a class parameter is
borrowed, and returning it is rejected as an escape from its owner.

Left alone: a shape with no stamped release (a tuple with owned fields, a handle
class), and an entry not proven to transfer. That is a
leak, never a second release or a free through the wrong primitive.

**Generic stdlib collections — owned element teardown.**
A `HashMap` / `HashSet` / `ArrayList` synthesises a field-freeing destructor
per monomorphised instance (`hir_builder::synth_dtor`). The raw template
(`type_params` non-empty) gets no synthesised destructor — it is never
instantiated as a value, so a dtor over its `TypeParam`-element backing could
never run; only the concrete instantiations (empty `type_params`) do. The
backing arrays are carried from the stdlib build with an abstract `TypeParam`
element, so the per-instance classification is re-derived once the element type
is concrete:

- A `Shared<U>[]` backing field frees each live slot via `RefcountDec` (the
  matching per-store `RefcountInc` is inserted by
  `instantiate::element_ownership::insert_element_incs` on every public mutator,
  balancing co-ownership across grows / rehashes).

> **The two halves of a pair are decided once, not twice.** `refcount_balance`
> emits the `RefcountInc` where a binding starts co-owning a live `Shared<T>`;
> `drop_insertion` emits the matching scope-exit `RefcountDec`. They are
> different passes walking the HIR differently, so "did this binding receive a
> co-ownership inc?" must have exactly one answer — it is classified in
> `axle_hir_facts::ownership::rc` and read by both. A dec whose inc was never
> emitted decrements a count that was never raised: the object is freed while
> another owner still holds it, and nothing on the failing path names the pass
> that got it wrong.
- A `string[]` backing field frees each live slot via `FreeString`. The field
  is stamped element-owning at instantiation
  (`HirProgram::owned_string_array_fields`, monomorphised `T[] → string[]`),
  which gates `field_cleanup::owned_field_cleanup` to pass
  `StringElemOwnership::Owned` to the shared classifier. A plain user `string[]`
  is never stamped, so its (possibly aliased) elements stay unfreed.

Rehash / grow copies each slot old → new as a **move** (an `Index`-valued
store, not a co-owning param store) and frees the old buffer bare, so a moved
element is never freed by the old buffer's teardown — the `FreeString` leaf
inherits this move-safety verbatim as a peer of `RefcountDec`.

The **reclaim** of an element displaced without a move-out — `HashMap.put` over
an existing key, an insert into a `remove` tombstone — is closed by a
`HirStmtKind::ReclaimSlot { place, cleanup }` node inserted before the
overwriting store. `instantiate::element_reclaim::insert_reclaim_and_mark_moves`
(sibling of the store-inc, under the same public-mutator gate) drops the
displaced slot; codegen (`hir_codegen::mem::reclaim_slot`) loads the slot,
null-skips, and dispatches on the **same** `ArrayElementCleanup` disposition as
the teardown walk (`FreeString` frees the displaced string, `RefcountDec` decs a
co-owned `Shared<U>`), so one mechanism unifies the `string` and `Shared<U>`
reclaims. A null (fresh / tombstoned) slot is a no-op, so a plain insert is
unaffected; the rewrite never runs in a rehash/grow helper (the displaced
element there is a move, not a drop).

The same rewrite settles the **acquisition**: a container takes its own
reference to every element it stores and never the caller's. A `Shared<U>`
element is acquired by the callee with a `RefcountInc` and is *not* consumed —
its caller keeps its own reference. A `string`, an owned class and a `Weak<U>` are
**taken**: the store is a move and the parameter is stamped
`ContainerMove::Consumes`, so the ownership flow check rejects a
use-after-move-into-collection with E0501. For a `string` the caller is what
makes that sound — `hir_passes::string_acquire` wraps the argument in a
`__string_clone` at the call site whenever its source survives, so the payload
the container takes has no other owner. Owned-class
(`HeapOwned`) elements are refused at instantiation with E0604
(`hir_builder::stdlib_class::instantiate::bounds`). The `DtorThenFree`
disposition of `ArrayElementCleanup::classify` exists, but no collection
reaches it, because the element's store-side acquisition is not stamped.

### Arena objects

A rewind is a bulk free and the arena keeps no record of what lived in the
chunks, so nothing about the *memory* can run a destructor. What runs instead is
a **registration**: when `hir_passes::escape::arena` promotes a class whose
finalization is not `Trivial`, the allocation site pushes `(ptr, dtor)` onto the
arena's finalizer list, and the rewind drains the list LIFO down to the frame's
mark before reclaiming the chunks. The cost is one push per object that
*carries* a destructor and nothing at all for the POD case, so the bulk-reclaim
model is intact — the list holds only what needs it.

The taxonomy is what makes the promotion decidable: `ClassFacts::finalization`
is `Trivial` / `FieldRelease` / `UserEffecting`, folded along the inheritance
chain, so a synthesised field-release destructor whose fields are themselves
arena co-residents is distinguishable from a `drop()` that closes a socket. A
class with no registered destructor function is not promoted even when its
verdict would allow it — there would be nothing to register.

See [`../tiers/arena.md`](../tiers/arena.md#destructors-on-rewind--a-registration-not-a-walk).

## `defer`

`defer stmt` is a **registration**, and `hir_passes::drop_insertion` is
what it registers with. The pass takes the `HirStmtKind::Defer` over at
the point the source wrote it and pushes the body onto the enclosing
block's cleanup frame — the same frame that holds that block's releases,
in the same list. Every exit of that block (fall-through, `return`,
`throw`, `break`, `continue`) then emits the frame in reverse
registration order. Codegen never sees the statement.

```axle
fn process(path : string) {
    let f = openFile(path);
    defer f.close();                 // runs at any exit of this block
    if (error) { return; }           // close() called here
}                                     // close() called here
```

**One list, because there is only one correct interleaving.** A `defer`
written *after* a declaration is, by construction, code that may read
what was declared — so it runs before that binding is released. A
declaration written *after* a `defer` creates a resource that `defer`
cannot name — so releasing it first is right. Reverse registration order
gives both, and no pair of separate lists can: the ordering question is
between the two kinds, not within either.

That is why the schedule is sema's. Scheduling the deferred body at
the terminator instead — the only position a codegen-side defer stack
can offer — puts it after every release of its own scope, so
`defer b.close()` frees a field the destructor of `b` has already
returned to the allocator.

```axle
class Buffer {
    cells : i32[];
    constructor(n : i64) { self.cells = new i32[n]; }
    fn close(self) : void { drop self.cells; }
}

fn main() : i32 {
    let b = new Buffer(8);
    defer b.close();     // must run BEFORE b's destructor
    return 0;            // …or glibc reports a double free
}
```

**A value leaving the block is bound first.** A deferred body is
arbitrary user code that runs as part of the exit, and both an exit
expression (`return x * 3`) and a block's tail result are evaluated
*after* the statements preceding them — so leaving one in place would
report what the deferred body wrote. When a frame owes a deferred body,
the value is hoisted into a temp before the chain and the temp is what
leaves; a `Unit` tail is demoted to a statement instead, there being no
value to bind. Guard:
`tests/samples/compile_pass/control_flow/try_finally_with_defer.axle`.

## `try-resources`

`try (a : T = init; …) { body }` is lowered by a desugar — `{ let a =
init; defer a.close(); … body }` — so the closes are ordinary `defer`
bodies, spliced by `drop_insertion` at every exit of the block (reverse
declaration order, on the throw path as well as the normal one).

The desugar happens in lowering, so the HIR holds **no** statement kind for
try-with-resources at all: there is no node to lower, to walk, or to reject,
and the construct exists only as the `let` + `defer` block it becomes. That is
what keeps one cleanup engine rather than two — a resource's close and a
hand-written `defer` are the same statement by the time anything downstream
reads them.

A `catch` / `finally` tail on the same `try` guards that block: the statement
lowers to the ordinary `try`/`catch`/`finally` with the desugared block as its
try-block, so the closes run before the first matching catch and before the
`finally`. A `finally` therefore puts the whole form under the async gate that
refuses an `await` inside a `try`-with-`finally`
([`../../errors/codes/concurrency.md`](../../errors/codes/concurrency.md)).

Guards: `tests/samples/compile_pass/errors/try_with_resources.axle` (the plain
form) and `…/errors/try_with_resources_catch.axle` (the tail and its order).

## Cleanup ordering at function exit

A single chain fires at every function-exit terminator (`Return` / `Throw` / unwind), in this order :

```
emit_pending_cleanups        (synchronized unlocks, MutexDestroy, …)
  → emit_owned_ffi_string_frees
  → caught-object frees        (objects of the catch handlers being left, floor 0)
  → emit_arena_rewind_if_used (the frame's mark, through emit_arena_scope_exit → axle_arena_reset_to_mark; per-loop scopes call emit_arena_scope_exit with their own mark)
  → terminator               (ret / resume)
```

A `synchronized` block contributes a frame to `emit_pending_cleanups` only when
its exclusion is observable: a block sema proved vacuous — its monitor is a
frame-local object nothing else can name — emits no lock and pushes nothing, so
it is absent from the chain entirely (see
[`synchronized`](../../codegen/runtime-interface/synchronized.md)).

`Break` / `Continue` follow the same chain bounded to the enclosing loop's frame. The deferred bodies and the scope releases are not steps of this chain at all — they are HIR statements sema already placed ahead of the terminator, which is why a `defer drop p` runs before the `synchronized` unlock that englobes it.

### Freeing a scratch read by the returned value

The returned expression is evaluated *after* the exit chain runs, so an owning local the value reads cannot simply be freed first — that would read freed storage. `drop_insertion`'s `Return` handler resolves this in three cases (`walk/return_exit.rs`):

| Case | Example | What's freed | Why |
|---|---|---|---|
| **POD** value reading an owning local | `return buf.length` | hoist the scalar into a temp, free **every** owning local, return the temp | a scalar can't alias freed storage |
| **non-POD**, reads a local *not aliasing it* — a scratch passed as a **borrowed** argument to a callee **proven to mint its own buffer** (an `OwnedStringProducers` callee, such as `bytesToString`, which copies the bytes) | `return bytesToString(buffer, n)` | hoist the result into a temp, free every owning local except the genuinely-escaping ones (`ExitRetention::locals_kept_by`), return the temp | a result that reaches no operand's storage leaves `buffer` freeable — without this the scratch leaks on every call |
| otherwise — the read may alias the result | `return buffer` | skip the free (kept live past the cleanup), return the value directly | freeing would risk returning a dangling pointer |

"Reads a local" includes a read through a **net-zero** `Shared<T>` alias (`let alias = cur;` read once as a projection receiver): the alias owes no release, but the value it projects lives in the object `cur` releases, so returning a field of the alias hoists the value into a temp ahead of the source's decrement (the block-tail exit does the same). Guard: `tests/samples/compile_pass/memory/net_zero_alias_projection_returned.axle`.

## Owned-local cleanup on a propagated exception

The chain above fires at the **statement-list** terminators. But when a
callee throws and the exception leaves a frame with **no enclosing
`try`**, codegen synthesises a post-call unwind edge that jumps straight
to exception propagation — it never reaches the normal scope-exit
statements, so the owned locals live at that point (a `Shared<T>`, an
owned `T[]`, a `HeapOwned<T>`, a `StackDtor` object, a `Weak<T>`) would
leak / leave the refcount imbalanced.

"Sema decides, codegen reads" closes the gap:

1. **Sema** (`walker_ops::stamp_throwing_calls`) snapshots the scope-exit
   cleanups active *at that point*, in LIFO order, for every site that can
   throw — all recorded by the `CallIdCollector`:
   - each throwing `Call`;
   - each ctor-invoking allocation expression (`HeapAlloc` / `StackAlloc` /
     `ArenaAlloc` / `SharedAlloc`);
   - each `Await` / `AwaitTimeout` — an await polls for a task's or a
     coroutine's throw exactly like a throwing call;
   - each `Spawn` — the task door and the `Thread::run` door raise
     `IllegalStateException` when the platform refuses a stack, a fault
     handler or a thread, or when a `run()` names no created thread still
     waiting to start. `Thread::create` only prepares the thread
     (`axle_thread_create` asks the platform for nothing), so its edge is
     never taken.

   It stamps them on **the raising node's own unwind edge**
   (`axle_hir_facts::cfg::unwind`: `CallEffect::site` for a call, the node's
   `UnwindEdge` for the rest). The edge rides the node, so it survives a clone
   the way a node-id-keyed table would not.
2. **Codegen** (`exceptions/post_call_check.rs`, `exceptions/unwind_route.rs`) on the no-enclosing-try path
   runs the active `finally`s, then re-emits the stamped cleanups
   (`emit_call_site_unwind_cleanups`) before `emit_unwind_propagation`. Each
   raising node feeds its own edge into the same post-call unwind check:

   | Site | Lowerer | Releases | Guard |
   |---|---|---|---|
   | a throwing constructor | `call_ctor` passes the allocation node's edge | the locals live at `new C(…)` | invariant `ctor_invoking_alloc_carries_unwind_cleanup_stamp`; sample `memory/owned_locals_freed_on_ctor_throw.axle` |
   | a throwing await | `concurrency/await_op.rs` reads the `Await` / `AwaitTimeout` node's edge | an owned local live across the await | sample `memory/owned_locals_freed_on_await_unwind.axle` |
   | a refused launch | `concurrency/spawn.rs` reads the `Spawn` node's edge | an owned local live across the launch, rather than outliving it | |

Sound against double-free: this edge propagates **out of** the frame, so
the normal-path decs for those same locals are never also reached, and
the set it re-emits is disjoint from the synchronized / FFI-string /
arena cleanups handled separately on the same edge.

### When the `try` is in the same frame

An exception caught by a `try` of the **same** function does not leave the
frame, and the catch still reads every binding declared before the `try`. So
what an exception releases is bounded, not the whole frame: the walker enters
each `try` body as a handler of its exit frames (`Walker::exits`), and both the
snapshot a throwing site is stamped with and the releases a `throw` statement
emits (`emit_throw_exit_decs`) start at the floor of the innermost `try` that
receives the exception. Which `try` receives it is `TryFrame::receives` in
`drop_insertion::unwind::unwind_reach`; the floor is the kernel's
(`ExitFrames::raising`). The catches and the `finally` are not inside the `try`
they belong to, and see the enclosing floor.

Codegen replays the stamped list on whichever edge it takes. With no enclosing
`try` it is `propagate_out_of_frame`, and the floor is 0, so the list is the
whole frame as above. Under a `try` it is `route_into_try_scope`, which runs
the abandoned `finally`s, then the stamped releases, then the synchronized
unlocks, then branches to the dispatch — and the list holds only what the `try`
body declared.

A site is decided by its **first** reading, and an empty list is a decision.
The `catch` expression is why: `let v = f() catch _ { … };` lowers to a
value-position block holding the `try`, which `rewrite_value_blocks` rewrites
before the declaration around it. The call is read once under the `try`'s
floor, where nothing is live above it, and again as part of the initialiser at
the frame's floor. Were the second reading allowed to fill the first, the edge
into the `catch` would release `outer` and the scope exit would release it
again. `drop_insertion::run` drops the empty entries before the map reaches the
program, so codegen never reads one.

Each direction of the bound has a sample: a `throw` must leave the locals
declared before the `try` to the catch
(`control_flow/throw_caught_in_same_frame_keeps_outer_local.axle`), a call
throwing into the `try` must release what the body declared
(`control_flow/call_throws_into_same_frame_try_frees_try_local.axle`), and a
`catch` expression must leave the frame's locals alone
(`control_flow/catch_expression_keeps_outer_local.axle`).

The floor is the innermost `try` that **receives** what the site raises, not
merely the innermost `try` (`drop_insertion::unwind::unwind_reach`): a clause accepts a
class and every subclass of it, a `throw` names its class through
`HirThrowStmt::thrown_class`, and a call names what its callee declares. A site
no `try` of the frame receives leaves the function, and its floor is 0 — the
same list a site with no enclosing `try` has always carried.

**A `throw` is exact, a declaration is an upper bound** (`Raised::These`
against `Raised::Declared`). The dispatch of a `throw` compares the class the
statement names, so a clause on a derived class never receives it. A callee
declaring `! Fault` may raise any class below `Fault`, so a `catch e : Sub`
around the call handles some of what it raises and lets the rest leave. One
site carries one list, and which path runs is known only at run time, so the
`try` **receives** the site whenever a clause sits on either side of a
declared class:

- the floor is that `try`'s, and the handler keeps what was declared before it;
- the bindings below the floor are the site's *withheld* list, replayed at the
  rethrow tail when no clause matched and the exception leaves the frame.

Reading the relation one way only gave such a site floor 0: the edge into the
handler released the whole frame, the handler ran, and the scope exit released
it again
(`control_flow/catch_subclass_of_declared_throw_keeps_outer_local.axle`; the
leaving path is `control_flow/declared_throw_past_subclass_catch_leaves_the_frame.axle`).
What the withheld list does not cover leaks on the leaving path, as for any
received site: an `async fn` body, and a binding declared between an outer
`try` and this one.

**The clause relation is read upwards, and that is not a detail.**
`HirProgram::catch_closure` answers it downwards, as a descendant list per
clause class, and that is what codegen's dispatch chain is emitted from — but
the index behind it is stamped in the analyses table, which runs after the
checks half `drop_insertion` belongs to. Read from here it is empty, and an
empty descendant list reads exactly like "this clause accepts only the class it
names": a `catch _` — whose clause names the root of the hierarchy — then
receives nothing, the buffer the `try` was entered with is released on the edge
into the handler, and the handler reads it. So the pass walks the **raised**
class's `base` chain instead (`axle_hir::program::base_chain_walk`, the walk
the closure itself is built from) and looks for a clause class on it: the same
relation, asked in the direction whose evidence is final at that point in the
schedule.

**Every ignorance reads as "this `try` receives it".** A floor too low
releases a binding the handler still reads. The ignorances:

- an unresolved callee;
- a callee declaring no `throws` at all;
- a clause whose type names no class;
- a `try` carrying a `finally`: it runs on the way out and may read below the
  floor.

**A `try` carrying a `finally` withholds the releases below it on every path
out**, the call-site edge included:

- The list a call site replays rides the edge that *enters* the dispatch
  chain, and the `finally` of the `try` being left runs in the rethrow block
  that chain ends in, after it.
- Freeing there would release under a `finally` that may reread the storage.
  On an mmap-tier buffer, the freed pages fault on that reread instead of
  returning stale data.
- The release is owed *after* the last `finally`, on the path where the
  exception leaves the frame. A call site stamps those withheld releases beside
  its own list (`UnwindCleanups::withheld`), a `throw` statement on its own
  payload (`HirThrowStmt::withheld`), and the rethrow tail with no scope left
  replays the list of the site the exception carries; see
  [`../../codegen/lowering/exceptions.md`](../../codegen/lowering/exceptions.md).
- A `throw` leaves out of its list every binding the thrown value reads, as the
  releases ahead of it do: one of them may be the exception in flight.
  `memory/local_before_try_finally_freed_when_throw_leaves.axle` counts the
  release on the leaving path, and
  `memory/local_before_try_kept_when_throw_is_caught_in_frame.axle` the path
  where an enclosing `try` of the frame catches it and nothing is owed.
- An allocation and an `await` stamp none, and an `async fn` stamps none, so
  those paths still leave the locals unreleased.

When the throwing site is a suspension **inside an `async fn`'s own
machine**, the snapshot needs two more steps: `drop_insertion` stamped it
against the pre-lowering body (raw `Local` / `Param` reads, on the
pre-segmentation `await`'s own edge), but `async_lowering` promotes every
local onto the frame and the segmenter mints a brand-new re-entry `Await`
node — the one codegen's post-call check reaches. `async_lowering::rewrite`
rewrites the edge's statements onto frame fields, and the segmenter
(`segments`, `emit_suspension`) hands the source `await`'s edge to the
re-entry node — see
[`../../sema/transforms/async-lowering.md`](../../sema/transforms/async-lowering.md).
Without both halves the cleanup is either silently orphaned (a leak) or run
against a stale `LocalId` (a UAF) once the machine resumes.

## See also

- [`allocator-routing.md`](allocator-routing.md) — `lower_alloc`, and the constructor call inside it
- [`../tiers/arena.md`](../tiers/arena.md) — the finalizer list and the rewind
- [`../tiers/shared-refcount.md`](../tiers/shared-refcount.md) — dtor invoked at strong=0

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| Owned-class (`HeapOwned`) elements of a generic collection | Refused with E0604 at instantiation (`hir_builder::stdlib_class::instantiate::bounds`). The `DtorThenFree` disposition exists but is unreachable from a collection. A `dyn Trait` element **is** supported: `slot_ownership::classify` stamps the move-in (`ContainerMove::Consumes`) and the `TraitObject` release, and the instance destructor's field walk dispatches on the slot's tag. | Lifting the gate needs the element's store-side acquisition stamped and the element fields stamped in `hir_builder::synth_dtor` for monomorphised instances, read by `field_cleanup::owned_field_cleanup`. |
| Release of owned locals when an exception leaves a `try` that has a `finally` | Built for a call and for a `throw` statement in a synchronous body. An allocation, an `await`, an `async fn`, and a local declared inside the outermost `try` still leak on that exit. | The exit release in [`../../codegen/lowering/exceptions.md`](../../codegen/lowering/exceptions.md). |
| Thread entries that return an owned value | Released on the worker by the launch thunk. A shape with no stamped release (a tuple with owned fields, a handle class) is left alone, which leaks. | `hir_codegen/concurrency/discard.rs` and the stamped `SpawnResult::Discarded`. |
