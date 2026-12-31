# Launch arguments and launch results

**What.** What a `spawn`, a `Thread` entry or an `await` does with the values that
cross the launch: the arguments the task takes over, and the value it hands back.

**Why.** A task outlives the statement that launched it. The frame that made an
argument may release it before the task reads it, or the task may return an alias
of an object its holder still releases. Each case needs one owner for every value,
decided before codegen runs.

**How to read it.** Sema stamps each launch (`HirSpawn`, `HirJoinCreate`) with the release its result owes; codegen reads the stamp on the worker or consumer side. A shape with no stamp is left alone (a leak), never released through a guessed primitive.

| Question | Section |
|---|---|
| Who releases an argument? | [Arguments](#arguments-the-task-owns-what-it-is-given) |
| When is an awaited value released? | [Results](#results-the-value-a-task-hands-back) |
| Another function launched it? | [A task another function launched](#a-task-another-function-launched) |
| Nobody awaits, or a field holds the handle? | [An array nobody awaits](#an-array-nobody-awaits), [a handle held in a field](#a-handle-held-in-a-field) |
| What about `Thread` entries? | [The value a `Thread` entry returns](#the-value-a-thread-entry-returns) |

## In the code

| Step | File (under `crates/`) |
|---|---|
| Proofs for a result | `2-sema/axle_sema_passes/src/hir_analyses/memory/launch_result/` (`proofs.rs`, `awaited.rs`, `handle_sources.rs`, `launchers.rs`, `future_fields.rs`) |
| Abandoned results | `hir_analyses::thread_result_release` |
| Worker-side release | `3-codegen/axle_codegen_lowering/src/concurrency/launch/discard.rs` |

Related: [`destructors.md`](destructors.md) (index),
[`../../codegen/lowering/concurrency.md`](../../codegen/lowering/concurrency.md)
(the launch thunks).

## Arguments: the task owns what it is given

A launch argument is not a borrow for the length of a call. The task:

- co-owns a `Shared<T>`;
- takes over an owned value, a `string` included, that the frame never names again.
  The worker runs the release the scope would have run;
- leaves a stdlib handle open; the frame closes it when it awaits every task it
  lent it to ([the proof](../../codegen/lowering/coroutine-await.md#a-stdlib-handle)).

A task whose target may hand part of an argument back takes over none of it: the
worker would release the argument under the value the task resolved to. The rule
per argument is in
[`../../codegen/lowering/concurrency.md`](../../codegen/lowering/concurrency.md#the-task-owns-its-arguments-for-its-whole-run).

## Results: the value a task hands back

A consumer owns the value only under the proof a direct call's result is released
under (`hir_analyses::memory::launch_result`). The target must return:

- an object or array it made, or was given through `own` (`HirFunction::returned_storage`);
- a `string` it minted (`returns_owned_string`);
- a `Shared<T>`, which gives the caller one count.

A target that never hands a value back (it throws, or never ends) has nothing to
alias. A target that may return an alias, such as
`fn child(h : Holder) : Node { return h.n; }`, resolves to an object its holder
still releases, and every release site below refuses it.

| Site | Released when |
|---|---|
| a `let` bound to an `await` or `.timeout(ms)` (`drop_insertion`, `acquisition`) | the awaited handle is followed to a proven launch in the same function: a `spawn`, a call that [returns one](#a-task-another-function-launched), or a local every write of which is one of these. A handle from a parameter proves nothing; one read from a `Future<T>` field proves when every store into that field does ([below](#a-handle-held-in-a-field)). |
| an awaited `string` (`ffi_string_ownership`) | the same proof, or a bodiless `Future<string>` shim |
| the objects inside an array one task returns, `let h = spawn pair(); let r = await h;` (`elem_ownership`) | every function the handle may have launched hands over the slots of the array it returns, the verdict a direct call of it is held to (`AwaitedValues::returned_by_only`) |
| the array an `await Future::all(..)` produces (`elem_ownership`) | its buffer always; its objects and strings when every child is a proven launch |
| an awaited value handed on to a second task (escape handover) | the same proof as the `let` |
| a value nobody consumes, such as a handle a `.timeout` gave up on (`SpawnResult::Handed { unclaimed }`, read by the runtime) | the target's stamped proof (`hir_analyses::thread_result_release`) |
| a child a cancelled join will not hand on (`HirJoinCreate::elem_drop`) | every child is a proven launch (`HirJoinCreate::collected`, stamped by `drop_insertion` and read by `join_release`) |

Each refusal is a leak: the value stays with whoever made it, or with nobody. It is
never a second release.

### A task another function launched

A function that returns a task hands over what the task resolves to when it would own it itself.
The answer is the callee's own verdict, so the awaiter never looks inside it:

```text
 fn work() : Node { return new Node(); }        returned_storage: the caller's
        ▲ runs
 fn start() : Future<Node> { return spawn work(); }
        ▲ calls                                 returned_storage: the caller's, read of the Node
 let r = await start();                         r is released here
```

| The function returns | Who answers |
|---|---|
| one task of an object, an array or a struct | `returns_fresh`: a `Future<T>` is judged by its `T`, and a `spawn` stands for what it resolves to |
| one task of a `string` | `returns_owned_string`, in the same way |
| an array of tasks | `launchers.rs`: the verdict above is about the buffer, so every handle put in the array is followed as well |

A copy of an array of tasks (`[...many()]`, `Future::all(many())`) is judged by what it copies.

| Doubt | Answer |
|---|---|
| one path returns a task that resolves to somebody else's object | the function hands nothing over |
| the task came in through a parameter | the same |
| the array was lent to a callee that may store into it | the same |
| the function returns its own result (`return deep(k - 1);`) | proves only once another path does |

Guard: `compile_pass/concurrency/a_task_launched_by_a_callee_gives_its_result_to_the_awaiter.axle`.

### An array nobody awaits

No statement of a body frees an array a task returned and nobody took, so its release is a fact
of the function that returns it.

```text
 drop_insertion          HirFunction::returned_array_cleanup
   │                       Some(what each slot is owed), or None: maybe somebody else's
   ▼
 returned_array_release  ValueRelease::Array(the type, what each slot is owed)
   │
   ├─ a machine ───────► machine_result_drop
   ├─ a task ──────────► SpawnResult::Handed { unclaimed }
   └─ a thread ────────► SpawnResult::Discarded(Walked)
```

Two proofs, the ones an awaited result is released under:

| Question | Proof | When it fails |
|---|---|---|
| is the buffer the caller's? | `returns_fresh`, the set `CalleeVerdicts` holds | nothing is released |
| are the slots the array's own? | `OwnedArrayProducers` | the buffer and the counted slots are released, and an object in a slot is left |

A string in a slot is always left: no producer proof covers a `string[]`.

Guard: `compile_pass/concurrency/array_result_nobody_awaits_is_released.axle`.

### A handle held in a field

A `Future<T>` field is proven when it is written somewhere and every store into it, anywhere in the program, is a handle the storing function proves a launch (`FutureFieldLaunches`, `launch_result/future_fields.rs`). The awaiter of `holder.f` then owns the value as the launcher of a local handle does.

One consumption: a `Future` is consumed once (E0510), and the holder's exit cancel of a handle already consumed releases nothing, so the awaiter is the only releaser.

| Doubt | Answer |
|---|---|
| a store from a parameter, a field, a compound update or an address taken, or from a call that hands no task over | the field is unproven |
| a class somebody extends (its field key is the receiver's static type) | unproven |
| a class whose layout is not written here, or a machine frame (the runtime fills it) | unproven |
| a field nothing stores into | unproven |

The fact rides on `CalleeVerdicts`, attached by `followed_across_functions` where the frame
and its caller must agree: `drop_insertion`'s program facts and the escape handover, which
both read it through `AwaitedValues`. Other readers keep the older answer, a leak.

## The array a join answers with

The join mints that array as it narrows its children, so the buffer is the awaiter's whatever
the children return. `AwaitedValues::awaited_owned` says so for a join awaited where it is
written and for one kept in a local that never holds another handle, copies included. A local
also written from a parameter or a field is not followed.

The slots are a second question: they are the awaiter's only when every child hands its value
over (`AwaitedValues::join_slots_owned`).

| What holds | Guard |
|---|---|
| each way to keep and await a join releases what it answers with | `compile_pass/concurrency/a_join_kept_in_a_local_gives_its_array_to_the_awaiter.axle` |
| a local that may hold somebody else's join is not trusted | `test_awaited_values_join_local_rewritten_from_a_parameter_is_not_owned` |

## The value a `Thread` entry returns

`join()` yields nothing, so no consumer narrows the value. The launch thunk releases
it on the worker right after the target returns. The release is stamped as
`SpawnResult::Discarded(release)` on the launch, and emitted by
`axle_codegen_lowering/src/concurrency/launch/discard.rs`.

| Value | Release on the worker |
|---|---|
| an owned object, made by the entry or handed back from an `own` parameter | its class destructor, then `free`, under a null guard (`alloc::array_free::emit_dtor_then_free` with `FreeDoor::Detached`, through `discard::drop_owned`) |
| a `Shared<T>` | `axle_refcount_decrement`; on the last drop, the destructor and `axle_shared_free` |
| a `string` | `axle_string_free` |
| a dynamic `T[]` | the element walk, then the buffer (`DiscardedRelease::Walked`), behind the exception flag |
| a struct with a destructor | the destructor over a spill of the returned value, behind the exception flag |
| a trait's object | the trait's tag dispatch (`HandedRelease::Trait`) |
| a stdlib handle the entry opened | the class's `__release` (`HandedRelease::Handle`) |

The release is owed only when the entry hands its caller ownership of the value: `hir_analyses::thread_result_release` asks `ResultProofs::launched_result_owner`, which rests on the callee's `returned_storage` and `returns_owned_string`. An entry that echoes a **borrowed** `string` argument leaves it to the frame that passed it, so it is released once.

An entry that took the argument through `own` hands the buffer home, and the worker frees it. An object argument never reaches this question: a class parameter is borrowed, and returning it is rejected as an escape from its owner.

A tuple that owns a part is a struct here
([`owning-tuples.md`](../../sema/transforms/owning-tuples.md)), so it takes the struct's
row.

Left alone: an entry not proven to transfer. That is a leak, never a second release
or a free through the wrong primitive.

## See also

- [`synthesised-destructors.md`](synthesised-destructors.md): the element walk a
  dynamic array result runs.
- [`propagated-exception.md`](propagated-exception.md): a refused launch raises
  `IllegalStateException` and replays the cleanups its frame owes on that edge.
