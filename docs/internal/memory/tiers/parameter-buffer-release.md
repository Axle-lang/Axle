# Who releases a buffer a parameter names

**What.** The release a callee owes for storage it reaches through one of its parameters: none for a `Borrowed` or `Mutable` parameter, one at scope exit for an `own` parameter.

**Why.** A borrowed buffer belongs to the caller, which releases it at its own scope exit. A callee that released it too would double-free it, and the crash would land in the caller, on a line that did nothing wrong.

**How to read it.** Each non-`own` parameter is withheld before any release claim exists: the parameter is a named backing (`Backed::Param`), and every local aliasing it collapses onto that name.

| Question | Section |
|---|---|
| Who releases, by convention? | [The caller's buffer](#the-callers-buffer-named-inside-the-callee) |
| `own`, written or not | [The `own` half](#the-own-half), [a written `own` parameter](#a-written-own-parameter) |
| A borrowed parameter a body evolves | [A written borrowed parameter](#a-written-borrowed-parameter) |
| What does the caller see? | [The caller's side](#the-callers-side-of-a-hand-off), [a body this program cannot see](#a-function-whose-body-this-program-cannot-see) |

## In the code

| Step | File (under `crates/2-sema/axle_sema_passes/src/hir_passes/memory/drop_insertion/`) |
|---|---|
| `own` parameters | `bindings/own_params.rs`, `bindings/own_param_binding.rs` |
| Written borrowed parameters | `bindings/caller_owned_params.rs` |
| Exit keep set | `walk/exit_retention.rs` (`ExitRetention::locals_kept_by`) |

## The caller's buffer, named inside the callee

A parameter is one of those names. Storage reached through one was allocated by
the caller, and who releases it is settled by the parameter's convention:

| Convention | Reads as | Release owed by the callee |
|---|---|---|
| `Borrowed` | caller retains ownership | none |
| `Mutable` | caller retains ownership | none |
| `own` | ownership transfers | yes — one, at scope exit |

Every non-`own` parameter is therefore **withheld** before any release claim exists:

```axle
fn sum(xs : i64[]) : i64 {
    let b = xs;              // an alias of the CALLER's buffer
    return b[0];             // …and no release is owed here
}

fn consume(own xs : i64[]) : i64 {
    let b = xs;              // this scope IS the owner
    return b[0];             // …one release, at its scope exit
}
```

A local that aliases a borrowed parameter collapses onto the parameter's backing, so it is granted no release of its own. The peeler that answers which storage an initialiser reaches returns that backing (`Backed::Param`) for a parameter. `self` resolves to the same name, so the receiver and the parameter it is cannot reach two backings.

### The `own` half

The `own` half of the same question is the mirror. There the callee *is* the owner — the caller drops its release at the argument — but it owed that release only through a **local**, since the ledger is filed at declarations and the scope stack is keyed by `LocalId`.

A parameter the body never binds was released by nobody: `fn take(own xs : i64[]) : i64 { return xs[0]; }` allocated its backing buffer and freed it never, and the same held for an owned object.

So a parameter this scope *solely* owns is given the binding its ownership
already means, at function entry:

```axle
fn take(own xs : i64[]) : i64 {
    // let __owned_xs = xs;   ← synthesised; the release is filed from here
    return xs[0];
}
```

"Solely" is the shared
[`ownership::param::capture`](../../sema/analyses/lowering-stamps/abi.md#param_ref_attrs)
verdict: the parameter owes the release only when its pointer never reaches a
position that is not a pure load-through.

- Every give-away is one of those positions — `drop xs`, `return xs`,
  `sink(own xs)`, `new Holder(xs)`, `spawn` — and so is a `let b = xs` re-bind,
  which is right rather than merely safe: that binding claims the release
  itself.
- A shape the walk cannot model reads as captured and the parameter is left
  exactly as it was, which is a leak and never a second release.

One consequence is worth stating because no `LocalId`-keyed test can see it: the
entry binding aliases a *parameter*, so a read of the parameter in an exit
expression is invisible to `HirExpr::local_reads` and to
`ExitRetention::locals_kept_by`. A scalar result is therefore hoisted into a temp
before the releases (always sound — a copy aliases nothing), and any other
result keeps the entry bindings alive, which leaks them exactly as before they
existed.

### The hand-off is filed the same way

And the hand-off is filed the same way, against the same backing. Every producer
that recognises one — `collect_moved_out`, `collect_frees_in_stmt`,
`ReleasedElsewhere::consumed_by_transition` — records it under a `LocalId`, and a parameter has
none, so nothing was recorded and a `let c = xs` re-bind was granted a release of
storage the hand-off had already given away:

```axle
fn take(own xs : i64[]) : i64 {
    let c = xs;
    let v = c[0];
    drop xs;       // exit 127: two releases of one buffer
    return v;
}
```

`own_params` writes the verdict into the ledger under `Backed::Param` before the
walk begins — a **claim** plus its entry binding when this scope is the sole
owner, a **withholding** when the body hands it on — so a later name collapses
onto that backing and gets whichever of the two it is. The re-bind stops being a
decision and becomes a lookup.

### An `own` parameter some exits hand on

A parameter handed on along one path is still this scope's on the others. Before
the walk, `bindings/own_param_binding` gives it the entry binding when one of
these holds:

| The body | Example | Released by |
|---|---|---|
| leaves by an exit ahead of the hand-off, a `return` or a raise | `if (c) { return null; } return a;` | that exit |
| hands it on by a `return` under a condition | `if (c) { return a; } return b;` | every exit that returns something else |
| gives it away in a branch and goes on | `if (c) { eat(own a); } …` | the exits, behind a [drop flag](../../sema/transforms/drop-insertion/drop-flags.md) |

```text
fn pick(own a : Node, own b : Node, c : bool) : Node
        if (c) ──► return a     releases b
           └─────► return b     releases a
```

A body that hands the parameter on by every path keeps it unbound: no exit owes
it anything. An array qualifies when its slots own no storage.

A body that runs as a machine follows the same rule. The binding is a field of the
task's frame, cleared where the value leaves
([`machine-lowering.md`](../../sema/transforms/machine-lowering.md)), so a task given
up midway releases it only while the frame still holds it.

Still a leak: a parameter handed on under a second name (`let d = a;`) and given
to a callee on one path, and one given to a `spawn` on one path.

Guards: `tests/samples/compile_pass/memory/own_parameters_each_return_leaves_are_released.axle`,
`tests/samples/compile_pass/concurrency/task_releases_the_object_it_does_not_hand_back.axle`
and the tests of `own_param_binding`.

### A written `own` parameter

A solely-owned parameter the body **writes** — `xs = new i64[4]` — is one
name holding several values, and a reclaim that reads only locals would release
none of them past the transferred one. `own_params` retargets such a parameter
onto its entry binding:

- every read and store of `xs` becomes one of `__owned_xs`, which is mutable,
  and the slot is read once, at entry;
- from there the binding is an ordinary owned local whose initialiser is the
  transfer, so `local_reclaim` releases each value a store supersedes and scope
  exit releases the last.

Which parameters are written — a store to the slot, or its address handed out —
is `HirBlock::binding_writes`' answer, the same scan `returns_fresh`
reads.

### An `own` parameter an exit does not name

Every claimed `own` parameter is read through its entry binding, written or not, so what an exit hands out names a *local* and the exit's local-keyed tests answer for it like for any other: `ExitRetention::locals_kept_by` keeps the binding a value names, and `bindings::borrow_alias` carries `let s = xs[0]; return s;` back to it.

A grow helper that copies `b[i]` into a fresh buffer and returns that buffer therefore releases `b`; one that returns `b`, an element of it, or a call that may name it, still withholds it. A scalar result is hoisted before the release.

An element or field address taken under `unsafe` (`&b[0] as ptr`) is not a hand-off of the parameter.

The capture walk reads it as its place for this pass alone (`InteriorAddress::FollowedByTheLedger`, in [`abi.md`](../../sema/analyses/lowering-stamps/abi.md#param_ref_attrs)), and the pointer is then an alias of the entry binding, as for a local: read before the exit, the parameter is released after the read; handed out, it is kept. `&b` itself still hands the parameter on.

An unwritten parameter keeps an immutable binding and no reclaim; a written one keeps the
mutable binding and the slot reclaim of [Element cleanup walk](element-cleanup-walk.md). Guards:
`tests/samples/compile_pass/memory/own_array_param_read_as_numbers_released_by_callee.axle`,
`tests/samples/compile_pass/memory/own_string_array_param_read_as_a_length_released_by_callee.axle`,
`tests/samples/compile_pass/memory/own_param_interior_address_read_under_unsafe_is_released.axle`
and the `test_own_array_param_*` cases of `own_params`.

### A written borrowed parameter

A borrowed parameter names storage the caller owns and releases. Source code
never re-binds a parameter (E0004): a body that evolves one copies it into a
`var`, and a value stored into that copy is this body's, which nobody else will
release:

```axle
fn f(a : i32[]) : i32 {
    var cur = a;        // starts on the caller's array
    var b = cur;
    cur = new i32[1];   // owned by `f`, released at its exit
    return b[0];        // still the caller's array
}
```

`bindings/caller_owned_params` treats such a copy as the parameter's entry binding: it starts on the **caller-owned backing** and releases nothing. The author's `var` is adopted as that binding (`HirBlock::param_copies`); a parameter a pass writes in the HIR gets a synthesised one, as a written `own` parameter does.

A store moves it onto a backing of its own (`rebind`, then the ordinary filing door) only when all three hold:

| Condition | Otherwise |
|---|---|
| the store is a statement of the block that declares the binding | a path reaches the exit without running it: a [drop flag](../../sema/transforms/drop-insertion/drop-flags.md) says whose value the name holds |
| the value is a heap array, a heap object or a call that hands its result over | this body does not own it |
| the name leaves by no door but a call argument the walk reads (`leaves_by_an_unwalked_door`) | the receiver releases the value, and so would the exit |

The last one is asked of the whole body. A name given away on one branch only takes the drop
flag as well, which the gift sets.

From there `local_reclaim` releases each value a later store supersedes and scope exit the last.

```axle
fn last(first : Node, turns : i32) : i32 {
    var cur = first;                          // the caller's
    for (i of 0..turns) { cur = step(cur); }  // ours: each turn releases the one before
    return cur.v;                             // released, unless no turn ran
}
```

A name the flag planner refuses stays on the caller's backing, and what a branch or a loop
stores in it leaks: a release at the exit would free the caller's value on the path that
skipped the store.

A parameter the body hands on in any form (returns it, parks it, passes it to a retaining callee, drops it) gets no binding: the receiver of that hand-off releases it, and a release here would be a second one. A machine, a receiver and a `mut` parameter are not rebound.

### The caller's side of a hand-off

And the caller's side of a hand-off reads the same convention. A callee that
hands an `own` parameter straight back leaves the storage owned by nobody: the
caller withheld its release at the argument, and the callee withholds its own
because returning it *is* the hand-off. The caller binding the result is again
its only owner and owes the one release:

```axle
fn hand_back(own n : Node) : Node { return n; }
let b = hand_back(make(1));      // `b` is the sole owner
```

### A function whose body this program cannot see

Such a function starts from the verdict its own build proved:

1. A stdlib method is compiled with its body once, by the stdlib build, which
   says in `HirFunctionExport::returns_fresh_alloc` whether the `returned_storage`
   stamp of the body is an object made on every path.
2. Every program receives the method as a body-less `native` declaration
   stamped by `HirFunctionExport::returned_storage_stamp`.
3. `returns_fresh::unread_verdict` enters it in the fixpoint as it is, and
   `drop_insertion` leaves the stamp as it came rather than re-deciding it over
   a body it does not have.

The parameters cross the same way, in the other direction: what the body does
with each argument travels as `HirFunctionExport::kept_params`, so a caller
does not release a buffer the callee stored
([`../ownership/escape-analysis.md`](../ownership/escape-analysis.md), "A body
compiled elsewhere").

Without that transport the declaration starts at `Unproven` and every object a
stdlib factory returns — `Json::parse` — is bound by a caller that registers no
release. The default runs toward the leak: an export that does not carry the bit
is never freed twice.

### What `returns_fresh` answers

`returns_fresh` answers that question from two provenances. The first is *was
this allocated here*; a returned `own` parameter is the second.

Read alone, the first leaves every object that goes through such a function
leaking from both sides at once: the caller sees a call it cannot prove fresh,
the callee sees a parameter it gave away.

The `T[]` shape does not share the problem, because the array declaration path
claims unconditionally rather than on a provenance.

The refusal the widening leaves standing is `return self`. A returned *borrowed* parameter and a returned field are both [E0513](../../errors/codes/ownership-and-bounds.md), so the alias shapes have largely stopped being expressible — but builder chaining has not, the receiver is the caller's object, and a release at the binding of the result would be its second.

The receiver is therefore excluded from the transfer whatever its declared ownership says.

A returned local that is **rewritten** keeps its verdict only when every write is a plain `a = <value>` and every value is itself proven (an allocation, or a call that hands its result over). The weakest of the initialiser and the stores is the verdict.

Anything else leaves it `Unproven`, the leak side: a compound write, `++`, an address taken, a store from a parameter or another name, a `match`, or a value that reads the local it overwrites (`a = new Node(a)`).

### Why a re-bind is an alias

The relaxation that makes `let b = xs` an alias rather than a hand-off is
[`CapturePolicy::decl_rebind_is_alias`](../../sema/analyses/lowering-stamps/abi.md#param_ref_attrs),
and the ledger is what pays for it: a second name is `alias`d onto the backing,
and a backing carries at most one release, so a re-bind cannot *become* a second
releaser. Counting it as a hand-off protected nothing and hid the parameter from
the only producer that could have filed for it — which is why `let c = b;` on an
`own` object leaked while the same shape on an `own i64[]` did not.

## See also

- [`dynamic-arrays.md`](dynamic-arrays.md): the buffer shapes a local can take, and the release each one gets.
- [`element-cleanup-walk.md`](element-cleanup-walk.md): the per-element walk an owned buffer runs when its elements own something.
- [`../ownership/call-retention.md`](../ownership/call-retention.md): what a callee keeps of an argument it is handed, the call-side view of the same question.
