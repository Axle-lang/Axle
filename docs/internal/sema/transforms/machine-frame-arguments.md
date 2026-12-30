# Machine frame arguments: who releases an argument the frame holds

**What.** The owner of each argument a coroutine receives. An `own` argument moves into the frame, a borrowed argument stays with its caller, and two kinds of argument are copied into the frame rather than moved.

**Why.** Caller and frame must agree on exactly one owner per argument. With two owners the object is released twice; with none it leaks. The escape walk, the caller's withheld release and the frame's teardown all read one stamp, so they cannot disagree.

**How.** `hir_passes::concurrency::lent_arguments` settles the owner once per creation, as `LentArguments` on the call, before any other pass reads it. The frame's teardown descriptor and the caller's release both follow that stamp.

## Who releases a moved-in argument

An `own` parameter is the frame's. A borrowed one stays its caller's wherever the
caller outlives the frame's last read, as for a call that does not wait: the
caller may read the object again, lend it again, and releases it once.

`hir_passes::concurrency::lent_arguments` settles this once per creation, as
`LentArguments` on the call, before any other pass reads it. It is the `lent_arguments`
stamping row of the pre-check table (`hir_passes/transforms_schedule/pre_check.rs`), and a
call it does not reach answers `FrameTakesOver`.

| The creation | `LentArguments` | Who releases a borrowed argument |
|---|---|---|
| `await f(o)`: the future is consumed where it is made | `CallerKeeps` | the caller |
| `spawn f(o)`, `Thread::run(f, o)` | `CallerKeeps` | whoever the launch's `ArgHandover` names |
| `let f = read(o);`, or a future returned or passed on | `FrameTakesOver` | the frame, which the caller may not outlive |

The frame's teardown descriptor follows the same stamp: a borrowed argument is
a field the frame releases only under `FrameTakesOver`, so a machine created
both ways has two descriptor tables
([codegen lowering, the teardown descriptor](../../codegen/lowering/coroutine-await.md#the-teardown-descriptor)).

Three readers take that one stamp, so an argument has one owner:

1. the escape walk, which keeps a lent object off the stack without calling it
   escaped;
2. `CallMoves::argument_holders`, which withholds the caller's release only when
   the frame takes over;
3. `CoroCreate`, which carries it to codegen. The frame's table marks a borrowed
   argument `SlotClaim::LentArgument`, and codegen leaves such an entry out under
   `CallerKeeps`.

An `await` of a block (`await { let o = new Obj(); read(o) }`) is not consumed in
place: the block releases `o` before the wait.

Guards: `tests/samples/compile_pass/concurrency/borrowed_argument_stays_with_its_caller_across_a_wait.axle`
and `spawn_waiting_body_releases_its_arguments_once.axle`.

Where the frame would take over, one more condition holds: the callee's result
cannot name the argument. The frame's fields `1..=P` are *moved in* by
`CoroCreate`, outlive the synchronous dispatch and are owned by the returned
`Future<T>`.

When the result can name the argument, the frame would release the object under
the value it resolved to. `fn a(h : Holder) : Node { sleep(1); return h.n; }`
is the case: it hands back an alias into `h`. Such an argument stays with the
caller, which keeps and releases it.

1. `drop_insertion` emits the argument's scope-exit teardown.
2. `machine_lowering` files no descriptor entry for it
   (`FrameLayout::moved_in_param_drops` files the entries of the arguments the
   frame keeps).

The predicate `launch_result::result_may_borrow_arguments` decides, and both
passes read it from the same call, so a field cannot be released twice.

The release side takes it through the one door `CallMoves::argument_holders`,
which strikes the coroutine frame from the holders when the creation leaves the
argument with the caller, or the result may name it.

`moved_out::collect_moved_out` and the departure positions (`value_positions`)
both ask that door. The caller that withholds a release and the position that
states a departure therefore never disagree.

The escape walk asks the same door, for a call an `await` consumes where it is
made. What it stamps on the argument's allocation is what `drop_insertion`
decides the owner from, so the two read one answer:

| The call | Argument's verdict | Why |
|---|---|---|
| `CallerKeeps`, a borrowed parameter | `OutlivesItsSlot`: the caller's, off the stack | the caller outlives the frame's last read; the frame holds its address across a suspension |
| `CallerKeeps`, an `own` parameter | `Escapes` | the frame releases it |
| future stored, returned, passed on or awaited later | `Escapes` | the frame may still read it after the caller's release |

Read as `Escapes` where the frame is struck, the argument had no departure to
leave by: the ownership kernel refused the site and nobody released it. The
awaited value is followed back to the argument it names
(`OriginMap::arguments_named_by` reads an `await` as its call), so
`return await view(h)` still escapes `h`.

The awaited value, which names the argument's storage, is a second name for it
(`CalleeReturns::arguments_named_by` reads an `await` as its call). The
caller's release of the argument is then the awaiter's too, and moving the
value out moves the argument: a leak where the answer is unsure, never a second
release.

A fresh object built in the argument position is named ahead of the `await` by
`own_arg_temps`, so the caller has a name to release it under.

## Arguments copied into the frame, not moved

Two kinds of argument are copied into the frame, not moved. For them
`CallMoves::argument_holders` strikes the frame as well, leaving the narrower
`retains_arg`.

| Kind | Why it is a copy |
|---|---|
| strong-refcounted argument | co-owned; rides `refcount_balance`'s inc-per-alias |
| **stdlib handle class** | an `i64` registry index: the frame captures the integer, the registration behind it gains no owner and the caller loses none |

For a handle class the caller keeps its scope-exit `CloseStdlibHandle`.

The question this settles is *which scope hands the slot back*, and the two
wrong answers fail in opposite directions.

| Wrong answer | Failure |
|---|---|
| the callee adopts the slot | use-after-free: the caller can go on using the handle after the coroutine has finished (`main` calling `srv.close()` after awaiting the acceptor that was passed `srv`) |
| neither owns it (the capture read as a move) | leaks one registration per call, never released |

`close()` is not that release. It shuts the resource down, the `Closeable`
contract lets a program call it twice, and the registration is handed back
exactly once by the compiler-stamped `__release`. A handler that closes and a
caller that releases are therefore not two releases of one thing.

Guard: `axle_cli`'s `handle_release_hir` holds both halves on the benchmark's
`batch()`/`handle()` split, and
`compile_pass/concurrency/socket_moved_into_handler.axle` runs the shape
end to end.

## See also

- [`machine-lowering.md`](machine-lowering.md): the transform that builds the frame these arguments are moved into.
- [`launch-checks.md`](launch-checks.md): the calls the gates refuse before a frame can share a stack with a caller.
- [`drop-insertion/withholdings.md`](drop-insertion/withholdings.md): the caller's withheld release, which this stamp decides for a borrowed argument.
- [`../../concurrency/frame-teardown.md`](../../concurrency/frame-teardown.md): who releases what a frame holds at teardown.
