# Freshness of a call's result

**What.** When a call's result is the only owner of the storage it holds, so the caller may release it, and the operands the call was given need not stay alive for it.

**Why.** A scope exit that cannot see the callee's body must withhold every operand the call received, which leaks them. A proof that the result reaches no operand's storage lifts that withholding for the shapes the proof covers.

**How.** `returns_fresh::compute` solves one verdict per function over the program, and `CalleeReturns::arguments_named_by` reads that verdict at a call's result. `drop_insertion` reads the verdict rather than resolving callees on its own.

```text
 once per body                                 every round, until no verdict climbs
 ReturnPaths::of ──────────────────────────►  ReturnPaths::verdict(callee verdicts)
 what the body writes, parks, transfers in,    what each `return` hands over, a call
 takes out of a field                          reading its callee's current verdict
```

A body whose return type no single owner can hold (`returns_single_owner`) has no
`ReturnPaths`: no round can prove anything of it.

## What a call's result may be made of

A scope exit has to know which of its locals the returned value may name, and
the hard case is a **call**: `return f(h)` yields something the callee chose,
and the caller cannot see the body. `drop_insertion`'s
`ExitRetention::locals_kept_by` asks the **result**, and withholds every operand
of the call unless a property of the result proves it reaches no operand's
storage:

`return "x" + words[0];` is no call: the bytes of each part are copied into a new string,
so the exit releases `words` once the string is built. A part that runs a call is still
walked, for what that call may have kept.

- **Plain data.** A number, a `bool`, a `char`, an `enum` without a payload, a
  `struct`, a tuple or a `T[N]` of those: the caller receives a copy of its bits
  (`HirProgram::names_no_storage`, read through `OwnershipFacts`; both walk the type
  with `HirType::addressed`). `Unit` is not
  even that. A struct holding a raw pointer is not plain data: it owns nothing,
  and still names what the pointer was taken from. Nothing is reachable
  through plain data, so the operands are pruned — bar the ones the callee's own
  convention parks past its return (`OwnershipFacts::retains_arg`: an `own`
  argument, a container that retains).
- **A `string` the callee is proven to mint.** The callees
  `OwnedStringProducers::call_returns_owned` collects — the native `string`
  shims, plus the functions every one of whose returns is an owning producer.
  Each of those shapes is a buffer of the callee's own (or rodata, which
  nothing frees), so the result names none of the operands.
- **A scalar buffer the callee builds and hands back.** A callee with a body
  whose declared result is a buffer of scalars (`i8[]`, `i64[]`) reaches no
  operand when every return path hands back either the allocation expression
  itself (`return new i8[n];`, an array literal) or a local declared from one
  that the body otherwise only indexes, measures or lends
  (`let out = new i64[2]; out[0] = …; return out;`). The buffer holds no
  pointer, and no other name exists to park it in an operand's field: the
  door is `IndexOnlyLocals::lending_and_returning`, the only one a bare
  `return x` passes. `hir_passes::drop_insertion::elements::fresh_arrays`
  collects the set. A local re-bound, stored, captured, read into a second
  name or passed to a call that may keep it stays outside it.
- **Everything else holds.** A `string` nothing proved to mint, a
  `Shared<U>`, a raw pointer, an array not built as above, a struct holding one of
  those, an owned object. Which way it
  errs: towards **holding**, so towards leaking — an open leak, described
  below.

Neither verdict the callee carries answers the question, and reading either as
an answer released storage the caller had just been handed:

- **Freshness** (`returns_fresh_alloc`) says what the result *is* — a freshly minted
  object is not that operand — and nothing about what it was *built from*:
  `fn inner(h : Holder) : Wrapper { return new Wrapper(h.buf); }` proves it mints
  its result and puts `h`'s buffer inside it. E0513 refuses returning a borrowed
  **parameter**, not storing a borrow of its field into a fresh object, and
  `return outer(inner(h))` freed `h`.
- **The argument's own convention** says who owns the value that was passed,
  never where the bytes that come back live: `fn firstOf(l : ArrayList<string>)
  : string { return l.get(0) ?? ""; }` hands back an element `l` still owns, and
  the exit that pruned `l` freed the payload it had just returned. That premise
  — *E0513 forbids returning a borrow* — reads one word too few in the same way.

### A fresh local that is also parked is not fresh

`let b = new i8[n]; self.buf = b; return b;` returns an allocation made on
the path, and a second owner holds it: the receiver's field. The verdict stays
`Unproven` for any name the body uses anywhere but as one of these
(`parked_locals`; a comparison such as `node == null` only looks, and parks nothing):

- the plain operand of a `return`;
- the base of an index, a field access or `.length`;
- a base of a bulk array statement (`ArrayCopy` / `ArrayFill` / `ArrayMove`): the
  copy loop `array_idioms` folded indexed it, so folding must not change the verdict
  (`HirStmtKind::bulk_array_operands`);
- a rename, by a `let` or by a store on a line of its own (`out = doc;`), a
  nullable widening included, and a call proven to hand its argument back
  (`let b = a.me();`, `ResultAlias::Input`);
- an argument whose callee provably does not keep it;
- an argument of a new object stored back under the same name
  (`head = new Cell(t, head)`): the old value goes into the object the name
  then holds, so the name stays the only holder of both.

The caller then registers no release for the result, and the receiver's teardown
is the block's one release.

The rule covers a handed-back `own` parameter and a local re-bound from one as
well: `fn park(mut self, own b : i8[]) : i8[] { self.buf = b; return b; }`
is not a transfer. A rename joins both names, so parking either parks both.

- The shapes above are refused upstream: reading a local after a field store or
  an `own` argument took it is E0501, so no accepted source reaches this
  analysis with them.
- `parked_locals` is the defence in depth for what the flow check does not see.
  Its guards are the unit tests in `returns_fresh.rs` and `parked_locals.rs`
  (`test_returns_fresh_*_parked_*`, `test_parked_locals_*`); the bulk-statement half
  also has `compile_pass/memory/field_replaced_by_an_idiom_copy_releases_the_old_buffer.axle`.

### A rewritten local is fresh only if every write is

`var a = new Node(1); a = new Node(2); return a;` returns the second
allocation, which only `a` holds. `returns_fresh` keeps a rewritten local proven
when each write is a plain `a = <value>` whose value is proven on its own
(an allocation, a handing-over call, another proven name) and does not read `a`;
the verdict is the weakest of the initialiser and the stores.

`out = doc;` reads as `let out = doc;` does: two names reach one storage, and the
exit that hands `out` out keeps it, whichever name holds the release. `doc` proves
only while nothing rewrites it. An array literal of pointers is an allocation too:
it lowers to a block that binds a buffer, fills it and yields it
(`HirExpr::fills_a_buffer_it_allocated`).

A value that reads `a` is usually a part of the old value (`a = a.next`), and
is refused. The one exception is a new object whose every read of `a` is a bare
argument its constructor consumes: `head = new Cell(t, head)` puts the old list
inside the new cell, so the store leaves `a` holding one object nothing else
names (`fresh_locals::moves_itself_into_a_new_object`). That is how a list is
accumulated, and the caller then releases all of it.

`parked_locals` asks the same question at the same door: a name rebuilt as
`name = new C(.., name, ..)` is not parked only when the constructor consumes
that argument (`ConstructorArgument::consumes_local`). A constructor that takes
it without consuming it leaves the old value named by the new object and by the
caller, so the name is parked.

A compound write, `++`, an address taken, a store from a borrowed parameter or
from an unproven local, and any other self-reading value (`a = new Node(a.next)`)
leave the function `Unproven`: the caller then registers no release, the leak
side. A transferred name keeps the stricter rule, no rewrite at all. Guards:
`test_returns_fresh_local_rewritten_*`,
`test_returns_fresh_list_built_by_consuming_itself_is_fresh` and
`drop_releases::test_rebind_then_return_is_released_by_the_caller`.

### A returned struct literal that carries a local

`return SB { xs: xs, n: n }` hands the caller a value whose field is the local
`xs`. The literal's freshness asks of each owning field whether it is storage
the body obtained; a local qualifies on a return path when it is a buffer of
scalars declared from a new allocation and every other use only indexes,
measures or lends it, with this literal's one field the only place it leaves
(`IndexOnlyLocals::lending_and_carried_out`, read through
`path_verdict::ReturnSources`). No `let` literal can name such a buffer, so the
other readers of a literal's freshness are unchanged. Guards:
`test_returns_fresh_literal_carrying_its_filled_buffer_is_fresh`, and the
refusals for one buffer in two fields and for a literal bound before it is
returned.

### A returned enum

Releasing an enum releases every payload it holds, so the value is worth what its
weakest owning payload is worth (`PathCtx::payload_storage`):

| Payload | The enum is |
|---|---|
| `new T(..)`, a fresh local, a string literal, a counted `Shared<T>` | a fresh allocation |
| an `own` parameter | solely owned |
| a borrowed parameter, a field, an element, one object in two payloads | unproven: the caller releases nothing |

One object can be in two payloads under two names, and releasing the enum would
release it twice. `ParkedLocals` reads every payload down to the binding it holds:

```text
 return Two::Both(a, a.me());          return Two::Both(a, b);   let b = a.me();
                  │  └─ hands back a                    │  └─ a second name of a
                  └─ a                                  └─ a
        one binding, twice ─► parked          one block, two names ─► parked
```

Guards: `test_returns_fresh_an_enum_over_*`,
`compile_pass/memory/an_enum_over_a_lent_object_does_not_release_it.axle`.

### A nullable result

A `T | null` over a single-owner `T` is a single-owner return
(`returns_single_owner` reads through the nullable). A `return null` hands the
caller nothing to release and nothing another name holds, so it is proven like
an allocation, and the other paths decide: `null` or `new T(..)` is the
caller's, `null` or `self.field` is not. The caller's release skips a null.
Guards: `test_returns_fresh_null_or_new_is_fresh`,
`test_returns_fresh_nullable_field_view_is_not_the_callers`.

### Freshness is not independence

A **method call** gets no special path — the receiver is an operand like any
other — and the distinction none of the branches above draws is the one the
remaining leak is made of. `ReturnedStorage` answers *can the result be this
operand's storage*. It does not answer *does the result outlive this operand's
release*, and a receiver is exactly where the two come apart:

```axle
let inp : SocketInputStream = sock.getInputStream();
return new Wire(inp.rawHandle(), false);
```

`getInputStream` mints a fresh stream, so the verdict is `FreshAlloc` and the
result provably is not `sock`. Pruning `sock` on that ground releases the
socket at the exit, and the `Wire` built from its handle then reads a closed
descriptor — an `IOException` out of a program that had none. Freshness is not
independence, and nothing computes independence, so the receiver is held and
the leak stays open.

The corpus covers the withholding from both sides:
`tests/samples/compile_pass/ownership/returned_field_of_a_borrowed_arg_outlives_the_call.axle`
(a field of a borrowed argument, which the freshness premise alone let through)
and
`tests/samples/compile_pass/ownership/returned_element_of_a_borrowed_container_outlives_the_call.axle`
(an element of a container, reached through the receiver and through an
argument). The rule is stated where it is applied, in
`ExitEscapeCollector::result_may_name_an_operand`.

### A dependence fact reaches a fresh result, never a projection

The fact the branches above lack is **dependence** — what the result is *made
of*, rather than whether it *is* an operand. It is a real gap, and it would
decide some shapes. Its one implemented form is the scalar buffer built at the
return (above); an unproven `string` result and a buffer reached through a local
still hold their operands.

**The dependence fact does not reach a projection**, and no formulation of it
does.

- When a callee returns a field or an element of what it was handed, the
  result *is* the operand's storage: every reading of "what the result is made
  of" places that operand in the answer, and the binding is retained.
- `fn field(self) : i8[] { return self.buf; }` on a binding the frame owns
  retains the binding because the binding's teardown frees the very buffer the
  caller was handed. Pruning it is a use-after-free, not a reclaimed leak.
- A `get(0)` whose callee body this compilation cannot read
  (`ArrayList::get`) earns the same verdict for the same reason: nothing
  proves the element is not the list's.
- A projection retains identically through the receiver and through a
  non-receiver operand, so a dependence fact cannot separate the two.

**What a projection leaks.**

- The **object that held the returned storage**, never the storage itself.
  `tests/samples/compile_pass/ownership/getter_result_relayed_through_a_local.axle`
  and
  `tests/samples/compile_pass/ownership/returned_field_of_a_borrowed_arg_outlives_the_call.axle`
  pin the storage as live.
- Reclaiming that object means **moving the field out** of it: its teardown
  skips the field's release, and the object is then freed. That is a
  handover, not a dependence fact, and this pass does not perform it.

### A local value's escape is one fact, read by every consumer

`place::escape::FrameEscapes` answers, for one body, which locals can outlive
its frame. A local escapes through a `return`, a `throw`, a body tail, a `spawn`
argument, a store into storage the call does not own, an argument to a callee
that retains it, or **a value it feeds a local that escapes** — `let f =
after.field(1)` hands `f` a struct copied out of `after`, so the two share one
answer. A freshly produced value (a concat, a non-aggregate call result) is not
a dependence edge: it owns nothing of its operands. Neither is a value whose
type **owns no resource, transitively** (`HirProgram::is_inert_value_ty`): a
struct of scalars a call hands back is a copy, so following the call into its
operands would pin the receiver over a value that holds no pointer. That
exemption is what lets `let c = self.kid[0]; return c.measure(ctx);` — where
`measure` returns a `Size` of two floats — leave `kid` reclaimable. A caller
with no inert-value table passes `FrameFacts::owns_nothing` as `|_| false` and
keeps the conservative answer (the owned-string disqualifier does).

Readers of the fact:

- the owned-string disqualifier — a candidate stored into a trivially finalized
  struct literal bound to a non-escaping local stays freeable, so
  `let line = slurp(); let row = Line { src: line };` frees `line`; an enum
  payload, a heap array or a dtor-bearing struct still disqualifies, because each
  releases the string itself;
- `store_away` and the non-retaining parameter table;
- any later pass that must decide whether a store leaves the frame.

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| Independence of a fresh result from its receiver | Open. A fresh result built from a receiver's field keeps the receiver alive, so the receiver's teardown is withheld and the owner leaks. | A dependence fact over `axle_sema_facts::ownership`, reaching fresh results but not projections. |
| Releasing the object that held a returned field | Not performed. The object leaks, and the field stays owned by it. | A handover that moves the field out of the object before its teardown. |

## See also

- [`escape-analysis.md`](escape-analysis.md): the escape pass that uses the freshness of a result.
- [`call-retention.md`](call-retention.md): what the callee keeps of its arguments, the other input to a call's result.
