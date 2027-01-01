# Freshness of a call's result

**What.** When a call's result is the only owner of the storage it holds, so the caller may release it, and the operands the call was given need not stay alive for it.

**Why.** A scope exit that cannot see the callee's body must withhold every operand the call received, which leaks them. A proof that the result reaches no operand's storage lifts that withholding for the shapes the proof covers.

**How to read it.** `returns_fresh::compute` solves one verdict per function over the program; `CalleeReturns::arguments_named_by` reads it at a call's result. `drop_insertion` reads the verdict rather than resolving callees itself.

| Verdict (`ReturnedStorage`) | Meaning | Caller |
|---|---|---|
| `Unproven` | the result may alias storage someone else releases (`return this`, a returned field, a native body) | registers no teardown |
| `SoleOwner` | every path gives storage the caller solely owns, at least one an `own` parameter handed back | releases it; no `noalias` |
| `FreshAlloc` | every path gives an allocation made on that path | releases it; an object also earns `noalias` |

`drop_insertion` stamps the verdict on the function (`HirFunction::returned_storage`), for the readers that run after it.

The verdicts are ordered, so a path takes the minimum of its parts and a function comes down to its weakest path.

## In the code

All paths are under `crates/2-sema/axle_sema_passes/src/hir_passes/memory/drop_insertion/`.

| Question | File |
|---|---|
| The verdict and its fixpoint | `program/returns_fresh.rs` |
| What each `return` hands over | `program/return_paths.rs`, `program/path_verdict.rs` |
| Rewritten locals | `program/fresh_locals.rs` |
| Names parked elsewhere | `bindings/parked_locals/`: `scan.rs` (the appearances), `renames.rs`, `before_return.rs` (the paths) |
| Which operands an exit keeps | `walk/exit_retention.rs` |

## The fixpoint

```text
 once per body                                 until no verdict falls
 ReturnPaths::of ──────────────────────────►  ReturnPaths::verdict(callee verdicts)
 what the body writes, parks, transfers in,    what each `return` hands over, a call
 takes out of a field                          reading its callee's current verdict
```

Every body is **assumed** to hand over a fresh allocation, and comes down to what its weakest path shows. That is what a recursive function needs, since one of its paths is its own verdict:

```text
 fn rows(n) : i64[] { if (n == 0) { return new i64[40]; } return rows(n - 1); }

                    path 1: new i64[40]   path 2: rows(n - 1)    rows
 from "unproven"    FreshAlloc            Unproven               Unproven    the caller leaks
 from "fresh"       FreshAlloc            FreshAlloc             FreshAlloc  the caller releases
```

The assumption is sound because a result exists only once the recursion ended. The innermost call ended on a path that calls nobody of the cycle, and that path was judged on its own; each call above it handed on what the one below did. Functions that only return each other's result never return.

One borrowed path brings the whole cycle down, and every caller that hands the result on. The kernel engine `descend_worklist` asks again only the bodies that call one whose verdict fell:

```text
 leaf falls ──► asks its callers again ──► middle falls ──► asks its callers again ──► …
                every other body keeps its verdict
```

Three neighbours rest on themselves the same way and start from the same assumption:

| Proof | Question |
|---|---|
| `elements/owned_array_producers.rs` | who owns the slots of a returned array of objects |
| `program/closure_env.rs` | who releases the environment of a returned function value, and how |
| `hir_analyses/memory/returns_owned_string.rs` | who releases a returned text |

A body whose return type no single owner can hold (`returns_single_owner`) has no `ReturnPaths`: no round can prove anything of it. A `string` is not in that set (its ownership is `returns_owned_string`'s), nor is a refcounted `Shared<T>`.

## What a call's result may be made of

A scope exit must know which locals the returned value may name. The hard case is a **call**: `return f(h)` yields something the callee chose.

`ExitRetention::locals_kept_by` asks the **result**, and withholds every operand of the call unless a property of the result proves it reaches no operand's storage.

| Result | Operands | Proof |
|---|---|---|
| plain data | pruned | it is a copy of bits |
| a strong `Shared<T>`, nullable or not | pruned | the callee raised a count for its caller, so the object outlives the handle it was read from |
| a `string` the callee mints | pruned | the buffer is the callee's own, or rodata |
| a scalar buffer the callee builds | pruned | it holds no pointer and no other name exists |
| the same operand on every path of the callee | that one held, the others pruned | the callee's `ResultAlias::Input` |
| anything else | held | |

The last proof is what releases the node here:

```text
 pub fn add(mut self, a : Node) : Desk { self.total += a.v; return self; }

 let r = c ? desk : desk.add(new Node(1));
                     │       └─ released at the end of the arm
                     └─ what `r` names
```

An operand the callee keeps past its return stays held, whatever the result is.
Guards: `walk/handed_back_operand_tests.rs`,
`compile_pass/memory/an_object_made_for_a_call_that_hands_another_back_is_released.axle`,
`compile_pass/memory/an_object_made_for_a_call_that_returns_a_handle_is_released.axle`.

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
- **Everything else holds.** A `string` nothing proved to mint, a `Weak<U>`, a raw pointer, an array not built as above, a struct holding one of those, an owned object. The error direction is **holding**, so leaking.

### Neither callee verdict answers the question

Reading either one as an answer releases storage the caller has just been handed:

- **Freshness** (`returned_storage`) says what the result *is* — a freshly minted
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

The caller then registers no release, and the receiver's teardown is the block's one release.

The rule covers a handed-back `own` parameter and a local re-bound from one too: `fn park(mut self, own b : i8[]) : i8[] { self.buf = b; return b; }` is not a transfer. A rename joins both names, so parking either parks both.

**Only a path that returns the name counts.** Parked on one path and returned on another, a name is the caller's: where it is returned, nobody else ever held it.

```text
   fn f(own c : Card, n : i32) : Card
   ┌──────────────┐  n == 0   ┌──────────────────────────────┐
   │ test         ├──────────►│ eat(own c); return new Card  │   parks c, returns another object
   └──────┬───────┘           └──────────────────────────────┘
          │ otherwise         ┌──────────────────────────────┐
          └──────────────────►│ return c                     │   no path comes here from above
                              └──────────────────────────────┘   ─► c is the caller's
```

`before_return.rs` reads it off the body's flow graph (`cfg::descent`, `HandlerWiring::FromEveryRaise`): a name stays parked when a point that parks it reaches a `return` that can hand it out.

| The `return` hands a name out when | Example |
|---|---|
| it reads the name | `return c;` |
| it reads another name of the same block | `let d = c; … return d;` |
| it reads a name filled with it, at any depth | `let pack = Pack { card: c }; return pack;` |

Every parked name counts, on whichever path, when the graph does not show all the paths: a `finally`, a `defer`, or a `break` / `return` inside a value. That side leaks and never frees twice.

Guards: `test_before_return_*`, and `compile_pass/memory/a_name_given_away_on_one_path_is_returned_on_another.axle`.

- The shapes above are refused upstream: reading a local after a field store or
  an `own` argument took it is E0501, so no accepted source reaches this
  analysis with them.
- `parked_locals` is the defence in depth for what the flow check does not see.
  Its guards are the unit tests in `returns_fresh.rs` and `parked_locals/tests.rs`
  (`test_returns_fresh_*_parked_*`, `test_parked_locals_*`); the bulk-statement half
  also has `compile_pass/memory/field_replaced_by_an_idiom_copy_releases_the_old_buffer.axle`.

### A rewritten local is fresh only if every write is

`var a = new Node(1); a = new Node(2); return a;` returns the second allocation, which only `a` holds.

- `returns_fresh` keeps a rewritten local proven when each write is a plain `a = <value>` that is proven on its own (an allocation, a handing-over call, another proven name) and does not read `a`. The verdict is the weakest of the initialiser and the stores.
- `out = doc;` reads as `let out = doc;`: two names reach one storage, and the exit handing out `out` keeps it. `doc` proves only while nothing rewrites it.
- An array literal of pointers is an allocation: it lowers to a block that binds a buffer, fills it and yields it (`HirExpr::fills_a_buffer_it_allocated`).

A value that reads `a` is usually part of the old value (`a = a.next`) and is refused. **The exception** is a new object whose every read of `a` is a bare argument its constructor consumes: `head = new Cell(t, head)` puts the old list inside the new cell (`fresh_locals::moves_itself_into_a_new_object`). That is how a list is accumulated, and the caller releases all of it.

`parked_locals` asks the same question at the same door: a name rebuilt as
`name = new C(.., name, ..)` is not parked only when the constructor consumes
that argument (`ConstructorArgument::consumes_local`). A constructor that takes
it without consuming it leaves the old value named by the new object and by the
caller, so the name is parked.

These leave the function `Unproven` (no release, the leak side): a compound write, `++`, an address taken, a store from a borrowed parameter or an unproven local, any other self-reading value (`a = new Node(a.next)`). A transferred name keeps the stricter rule, no rewrite at all.

Guards: `test_returns_fresh_local_rewritten_*`, `test_returns_fresh_list_built_by_consuming_itself_is_fresh`, `drop_releases::test_rebind_then_return_is_released_by_the_caller`.

### A returned struct literal that carries a local

`return Pack { node: node, n: n }` hands the caller a value whose field is the local
`node`. The literal's freshness asks of each owning field whether it is storage the
body obtained.

```text
 let node = new Node(4);        proven: the body solely owns it
 node.v = look(node);           used here: read, written into, lent
 return Pack { node: node };
          │              │
          │              └─ this exit does not release `node`
          └─ the value is new, so the caller releases it, and `node` with it
```

The local is judged as `return node;` would judge it (`path_verdict::ReturnSources`):

| Question | Answered by |
|---|---|
| is every value it was given the body's alone? | `fresh_locals`, or the `own` parameter it is |
| does something else hold it too? | `ParkedLocals`: a field store, a callee that keeps it, a second part of the literal, a literal bound to a name first |
| may a field take it over? | its type: an object, or a buffer of scalars |

A `string` has its own temps (`SoleUseTemps`), and who owns the slots of any other
array is a proof of its own.

A path that leaves by such a literal hands the local on along that path only, as
`return node;` does: the other paths still release it (`bindings/beyond_use`).

Guards: `test_returns_fresh_literal_carrying_*`;
`compile_pass/memory/a_returned_struct_hands_over_the_object_it_names.axle`; refusals
for one name in two fields and a literal bound before it is returned.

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

A `T | null` over a single-owner `T` is a single-owner return. `return null` hands nothing to release and nothing another name holds, so it is proven like an allocation and the other paths decide.

| Paths | Result is the caller's |
|---|---|
| `null` or `new T(..)` | yes (the release skips a null) |
| `null` or `self.field` | no |

Guards: `test_returns_fresh_null_or_new_is_fresh`, `test_returns_fresh_nullable_field_view_is_not_the_callers`.

### Freshness is not independence

A **method call** gets no special path: the receiver is an operand like any other. `ReturnedStorage` answers *can the result be this operand's storage*, not *does the result outlive this operand's release*, and a receiver is where the two come apart:

```axle
let inp : SocketInputStream = sock.getInputStream();
return new Wire(inp.rawHandle(), false);
```

`getInputStream` mints a fresh stream, so the verdict is `FreshAlloc` and the result is not `sock`. Pruning `sock` on that ground releases the socket at the exit, and the `Wire` built from its handle reads a closed descriptor: an `IOException` from a program that had none. Nothing computes independence, so the receiver is held and the leak stays open.

The rule is applied in `ExitEscapeCollector::operands_named_by`. Guards:

- `tests/samples/compile_pass/ownership/returned_field_of_a_borrowed_arg_outlives_the_call.axle` (a field of a borrowed argument);
- `tests/samples/compile_pass/ownership/returned_element_of_a_borrowed_container_outlives_the_call.axle` (an element of a container, via the receiver and an argument).

### A dependence fact reaches a fresh result, never a projection

The missing fact is **dependence**: what the result is *made of*, rather than whether it *is* an operand. Its one implemented form is the scalar buffer built at the return; an unproven `string` result and a buffer reached through a local still hold their operands.

**No dependence fact can reach a projection.**

- When a callee returns a field or an element of what it was handed, the
  result *is* the operand's storage: every reading of "what the result is made
  of" places that operand in the answer, and the binding is retained.
- `fn field(self) : i8[] { return self.buf; }` on a binding the frame owns
  retains the binding because the binding's teardown frees the very buffer the
  caller was handed. Pruning it is a use-after-free, not a reclaimed leak.
- A `get(0)` whose callee body this compilation cannot read
  (`ArrayList::get`) earns the same verdict for the same reason: nothing
  proves the element is not the list's.
- A projection retains identically through the receiver and through a non-receiver operand, so a dependence fact cannot separate the two.

### What a projection leaks

- The **object that held the returned storage**, never the storage itself.
  `tests/samples/compile_pass/ownership/getter_result_relayed_through_a_local.axle`
  and
  `tests/samples/compile_pass/ownership/returned_field_of_a_borrowed_arg_outlives_the_call.axle`
  pin the storage as live.
- Reclaiming that object means **moving the field out** of it: its teardown
  skips the field's release, and the object is then freed. That is a
  handover, not a dependence fact, and this pass does not perform it.

### A local value's escape is one fact, read by every consumer

`place::escape::FrameEscapes` (`axle_sema_facts`) answers, for one body, which locals can outlive its frame. A local escapes through:

- a `return`, a `throw`, a body tail, a `spawn` argument;
- a store into storage the call does not own;
- an argument to a callee that retains it;
- **a value it feeds to a local that escapes**: `let f = after.field(1)` hands `f` a struct copied out of `after`, so the two share one answer.

A freshly produced value (a concat, a non-aggregate call result) is not a dependence edge, nor is a value whose type owns no resource transitively (`HirProgram::is_inert_value_ty`): a struct of scalars is a copy. That exemption lets `let c = self.kid[0]; return c.measure(ctx);`, where `measure` returns a `Size` of two floats, leave `kid` reclaimable. A caller with no inert-value table passes `FrameFacts::owns_nothing` as `|_| false`, keeping the conservative answer (the owned-string disqualifier does).

Readers of the fact:

- the owned-string disqualifier: a candidate stored into a trivially finalized struct literal bound to a non-escaping local stays freeable (`let line = slurp(); let row = Line { src: line };` frees `line`). An enum payload, a heap array or a dtor-bearing struct still disqualifies, because each releases the string itself;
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
