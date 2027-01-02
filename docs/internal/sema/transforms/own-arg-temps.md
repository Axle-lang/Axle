# `own_arg_temps` — naming an owned rvalue so a release can be filed

**What.** Binds an owned rvalue to a fresh local so its release can be filed, and
holds a counted handle for the length of a call that may release it.

**Why.** A value that never becomes a local is never released, and a handle lent out of a
field can be released by the callee that reads it.

**How to read it.** The reason first, then where the pass names a value.

| Item | Where |
|---|---|
| Pass | `crates/2-sema/axle_sema_passes/src/hir_passes/memory/own_arg_temps.rs` |
| Operand | `crates/2-sema/axle_sema_passes/src/hir_passes/memory/own_arg_temps/operand.rs`: how one is handed over and what it leaves behind |
| Walk | `crates/2-sema/axle_sema_passes/src/hir_passes/memory/own_arg_temps/operands.rs` (ahead of the statement) and `crates/2-sema/axle_sema_passes/src/hir_passes/memory/own_arg_temps/in_place.rs` (where the value stands) |
| Name and value parted | `crates/2-sema/axle_sema_passes/src/hir_passes/memory/own_arg_temps/filled_in_place.rs` (an owed argument behind a pin) |
| Block opened | `crates/2-sema/axle_sema_passes/src/hir_passes/memory/own_arg_temps/opened_block.rs`: an inline `catch` ([below](#the-value-of-an-inline-catch)) |
| Struct, enum or `T[N]` that owns | `crates/2-sema/axle_sema_passes/src/hir_passes/memory/own_arg_temps/owned_value.rs` ([below](#a-struct-an-enum-or-a-fixed-array-built-in-the-argument)) |
| Arguments of `super(…)` | `crates/2-sema/axle_sema_passes/src/hir_passes/memory/own_arg_temps/super_args.rs` ([below](#the-arguments-of-super)) |
| Index of an emptied slot | `crates/2-sema/axle_sema_passes/src/hir_passes/memory/own_arg_temps/emptied_slot.rs` ([below](#the-index-of-an-emptied-slot)) |
| What an operand needs to stay readable | `crates/2-sema/axle_sema_passes/src/hir_passes/memory/own_arg_temps/holds.rs`, one answer per operand ([below](#an-object-a-later-argument-may-free)) |
| Handles held | `crates/2-sema/axle_sema_passes/src/hir_passes/memory/own_arg_temps/held_handles.rs` for an operand, `held_views.rs` beside it for a name; both follow `crates/2-sema/axle_sema_passes/src/hir_passes/memory/caller_reach/` |
| Plain objects held | `crates/2-sema/axle_sema_passes/src/hir_passes/memory/own_arg_temps/held_objects.rs`: an argument a later one may free ([below](#an-object-a-later-argument-may-free)) |
| Texts made on the way | `crates/2-sema/axle_sema_passes/src/hir_passes/memory/own_arg_temps/made_texts.rs` ([below](#a-text-made-on-the-way)) |
| Row | a blocking-checks schedule row, after `ownership` and before `drop_insertion`, whose vocabulary it widens |

## Why it exists

Every provenance of sole ownership `drop_insertion` recognises is recognised in
initialiser position, against a `VariableDecl`'s local.

A value that never becomes a local is never released. Without this pass, `sum(make(), 3)`
would free nothing it allocates, where `let b = make(); sum(b, 3)` frees all of it.

The pass therefore decides nothing about ownership. It names the argument, and lets the
analysis that works on names decide. That includes withholding a release for an argument
the callee takes with `own` (a move out of the temp).

## A `new T(…)` argument

A `new T(…)` argument is the same position, and what the constructor does with
it decides the rest.

| The constructor | The argument is | Example |
|---|---|---|
| only reads it | lent, like a function's: named, the caller releases it | `new Holder(new Tag(5))` over a constructor that copies `t.v` |
| parks it in a field | the object's from then on: not named, a name would release it twice | `new Holder(new Tag(5))` over a constructor that stores `t` |
| parks a strong `Shared` | named: the field co-owns the count it raises; the caller's own end has no name | `new Holder(share new G())` leaks that end |

### The arguments of `super(…)`

A derived constructor hands them to the one of its base, and the table above decides each
of them. The call is a statement that yields nothing, so the walk of expressions never
meets it: `super_args.rs` hands its operands to the same ordered walk.

```text
 Derived(k) { super(share new Tag(k)); }

 let t = share new Tag(k);      count 1, held by t
 super(t);                      count 2, the base stores it in its field
 release(t);                    count 1, held by the field alone
```

Without the name, the count the value was made with has no owner, and the object the field
holds outlives the derived object.

## A text made on the way

A text made by a call, a `+` or an `await` is a buffer of its own. Read as an operand, it goes
back to nobody: `size(made())`, `made().length`, `made() == "x"`. It takes a name whatever the
operation is, and [`ffi_string_ownership`](../analyses/effects/ffi-string-ownership.md) frees
the name when the buffer is proven to be the frame's.

This pass is the only one that moves an operand, so the operands on the left of a text are
still evaluated before it:

```text
 show(h.n, h.rename())     `rename` changes `n`

 let n = h.n;              a number that acts is copied first
 let t = h.rename();
 show(n, t);
```

| The text | Named |
|---|---|
| an operand of a call, an operator, an index, a length, a concatenation, a literal, a `throw` | yes |
| on a side that may not run, or in a condition asked at each turn | yes, in a block where it stands |
| behind an operand that cannot move | yes, [declared without a value](#behind-a-pin-the-name-and-the-value-part) and filled where it stands |
| the value of a `let`, of a store, of a `return`, or the scrutinee of a `match` | no: it has a receiver |
| a literal, a name, a field | no: it has an owner. A later operand may still free it: see [below](#an-object-a-later-argument-may-free) |
| in a body carried from the library's own build | no: its releases are already written |

Guards: `own_arg_temps/made_texts_tests.rs` and
`tests/samples/compile_pass/strings/an_argument_is_read_before_the_text_written_after_it.axle`.

## A closure written in the argument

`call(() => p.v)` names the closure when its environment is on the heap, and so does
`call(made(3))` for the closure a call hands back. The name releases the environment, unless the
callee keeps it. A closure whose environment is in the frame has nothing to release and stays
where it is.

## A struct, an enum or a fixed array built in the argument

Such a value has no address of its own to free. Its release runs through its fields, the
payload of its variant or its elements, and is filed against a name
(`own_arg_temps/owned_value.rs`).

| The argument | Named |
|---|---|
| a literal or a call result that owns storage: `read(Slot::Full(new Node(1)))`, `read(full(1))` | yes |
| a `T[N]` literal of owning elements, whatever they are: `sum([new Node(1), node])` | yes |
| a choice whose arms are all of those | yes, one name for the choice |
| a choice with an arm that is a name | no: that arm has an owner |
| a value whose fields own nothing | no: there is nothing to release |
| a value a constructor keeps | no: it is the object's |

## An object a constructor or a literal keeps, while a later operand may raise

A constructor takes its argument over when it runs. An argument evaluated in between may raise,
and then it never runs: the new object is nobody's
(`own_arg_temps/waits_for_a_raise.rs`).

```text
 new Pair(made(1), number())
          ───┬───  ────┬───
             │         └─ may raise ──► the object waits: it takes a name
             └─ new, kept by `Pair`

 let arg = made(1);
 new Pair(arg, number());        the edge of `number()` releases `arg`
```

| The later arguments | The object |
|---|---|
| one may raise (`callee_may_raise`) | is named, and given by its name |
| none can | goes straight to the constructor |

A part of a literal waits the same way:

| Literal | Waits under a name |
|---|---|
| enum | `Slot::Full(made(1), number())` |
| struct | `Pack { node: made(1), k: number() }` |
| tuple | `(made(1), number())` |
| array | `[made(1), made(2), new Node(number())]`, both of them |

Two shapes leak when the later operand raises: an object behind a pinned operand, which keeps no
name, and a new row of an array of arrays (`[[made(1)], [new Node(number())]]`), since only an
object of the heap waits.

## Where it lifts

It lifts the owed arguments of every call in the **evaluated-in-order part** of
a statement's expression:

- a bare expression statement, a `let` initialiser, a `return` operand, an `if`
  condition;
- below those, the operands of arithmetic, comparison and bitwise operations, a
  unary, a cast, the awaited call of an `await`, the receiver of a read (a field,
  an element, a length) then the index of an element, the parts of a concatenation,
  the value of a store into a place reached without acting, the arguments of a
  call, and the condition or left side of `?:`, `&&` and `||`;
- the arguments of an `await spawn f(new T())` whose result may name one of
  them, asked at the awaited type; any other launch leaves a fresh argument to
  its task;
- the value a block yields, whose names land at the end of that block.

The declarations land ahead of the statement, in the order the expression
evaluated them.

## Where it names in place

What cannot move is named where it stands: a block takes the place of the value,
makes the names and yields the value (`Binder::name_inside`).

```text
 n = yes ? peek(make()) : 0;

 n = yes ? { let t = make(); peek(t) } : 0;      t is released when the arm ends
```

One walk decides between the two, operand by operand:

```text
 lift_operand(value)
  │
  ├─ operands in a known order ──► lift_in_order
  │     call, new, arithmetic,       │
  │     field, element, length, +    │
  │                                  ├─ nothing pinned yet ──► lifted ahead of the statement
  │                                  └─ behind a pin ────────► name_behind_a_pin
  │
  ├─ a side that always runs ────► lift_operand      condition, left side, scrutinee
  ├─ a side that may not run ────► name_inside       arm, guard, right side
  ├─ an unmodelled order ────────► name_inside, each operand
  └─ a leaf, a place, a launch ──► left as it is

 name_behind_a_pin(operand)
  │
  ├─ it owes its release, to the caller ──► fill_in_place    name ahead, value in place
  ├─ it is a text made there ─────────────► fill_in_place    the same, the name without a value
  └─ anything else ───────────────────────► name_inside

 name_inside(value)
  │
  ├─ lift_operand(value) names nothing ──► value unchanged
  └─ it names t1, t2 ────────────────────► { let t1 = …; let t2 = …; value }
```

| The value | Why it cannot move |
|---|---|
| the right side of `&&`, `||` and `??`, an arm of `?:`, a guard or an arm of `match` | it runs on some paths only |
| the condition of a `while`, a `do … while` or a `for` | it runs on every turn, a declaration ahead of the loop runs once |
| what an operand is made from, behind an acting one that cannot be copied ([below](#the-order-rule)) | it would run ahead of that operand |
| a part of a literal none of whose objects waits and none of whose parts makes a text | the literal stays whole |
| the value of a store whose place must be found first ([below](#the-value-of-a-store)) | the place is evaluated first |

A block yields its value after its statements and before its releases:
`drop_insertion` computes a tail that reads what a release frees ahead of that
release. The name carrying it past the release is no second holder
(`HirBlock::value_only_its_tail_reads`), so `let o = yes ? next(make()) : make();`
still owns what either arm made.

## The order rule

A lifted argument lands ahead of every operand left behind. So it is lifted only while
each operand before it is either:

- **inert** (`HirExpr::is_inert_operand`: a name, a constant, or arithmetic over those that
  cannot trap), or
- a plain scalar that is itself moved into a temp to keep its place.

`peek(new A()) + peek(new B())` becomes `let a = new A(); let first = peek(a);
let b = new B();` and the expression `first + peek(b)`.

An acting operand that is not a plain scalar (an object, a handle) cannot be copied into a
temp without a second owner. So it **pins** the order, and nothing after it moves:

| Behind a pin | What is done |
|---|---|
| what a later operand is made from | named in place |
| a later argument that owes its release | its name and its value part ([below](#behind-a-pin-the-name-and-the-value-part)) |
| a later argument the callee takes with `own` | left as it is: the callee releases it |

A read of a name is an acting operand when what follows can change the name. That is so in
two cases:

- a later operand writes it: `f(x, make(x = 5))` hands `f` the `x` read before the store
  (`BindingWrites::after_each`);
- its address is taken somewhere in the function, since a lifted call can write it through
  the pointer (`AddressTaken`).

`AddressTaken::moves_unseen` asks both.

The receiver's handle and an indirect call's callee expression are evaluated
with the call and obey the same rule: a handle read out of an index or a call
pins the order.

## Behind a pin, the name and the value part

`both(h.view(), made(2))` leaves two wrong places for `let t = made(2)`:

- ahead of the statement, it would run before `h.view()`;
- in a block of its own, it would be released before `both` reads it.

So the name goes ahead, at null, and the value stays where it was written.

```text
 source      both( h.view() ,  made(2) )

 HIR         var t : Node | null = null;             acts on nothing, so it can go first
             both( h.view() ,  { t = made(2); t } )

 at run      t = null ─► h.view() ─► t = made(2) ─► both(..) ─► scope exit: release t
                            │            │
                            └─ throws ───┴─ throws ─► release of a null: frees nothing
```

`drop_insertion` already owns a variable that starts at null
([`drop-insertion/ledger.md`](drop-insertion/ledger.md)), so nothing else is needed.
A struct has no null to start at: one made behind a pin is declined. A text needs none:
`let t : string;` frees nothing until its one store.

A `new` that an earlier pass placed in the frame or in the arena goes back on the heap here
(`build_on_the_heap`), and the decision journal says so. The name is released by its type, as an
object of the heap, and one frame slot would not do either: the condition of a loop builds the
next object while the name still holds the last.

```text
 while (h.view().fits( { t = new Box(n); t } ))
                             │
                             └─► heap: the store releases the last box, then keeps the new one
```

## The value of an inline `catch`

`made() catch _ { … }` lowers to a block that declares a name, fills it from the `try` or from
the handler, and yields it. The object then has a name, but one that ends with the block, and no
release is looked for inside. The block is opened:

```text
 let n = made() catch _ { spare() };

 lowered      let n = { let t : Node; try { t = made(); } catch _ { t = spare(); } t };

 who receives the value?
   │
   ├─ a name (`let n`, `n = …;`) ──► it is filled itself, and `t` goes away
   │        let n : Node;
   │        try { n = made(); } catch _ { n = spare(); }
   │
   ├─ a name, through a choice ────► the choice is opened around it, and each arm fills `n`
   │        let n : Node;                                     let n = c ? { … t } : other();
   │        if (c) { try { n = made(); } catch _ { n = spare(); } } else { n = other(); }
   │
   ├─ an argument (`read(…)`) ─────► the name the argument is given is filled the same way
   │        let arg : Node;
   │        try { arg = made(); } catch _ { arg = spare(); }
   │        read(arg);
   │
   └─ a wider type (`Node | null`) ► `t` stays, ahead of the statement
            let t : Node;
            try { t = made(); } catch _ { t = spare(); }
            let n : Node | null = t;
```

Both are shapes `drop_insertion` answers for already: a variable declared without a value, or one
given a new value ([`drop-insertion/drop-flags.md`](drop-insertion/drop-flags.md)). Filling `n`
itself matters when it held an object: that object has one store to be released at.

The objects the block makes are built on the heap, wherever the tier passes had put them. Those
passes read the block closed, saw its object leave it for good, and could not know that one name
would release it beside what the call hands over:

```text
 catch _ { t = new Node(3); }

   left in the arena     n's release frees it ──► the rewind runs its `drop()` again
   built on the heap     n's release frees it ──► nothing else does
```

| The block | Opened |
|---|---|
| declares only the name it yields, which nothing reads before the end (`HirBlock::name_it_only_fills`) | yes |
| holds another name or a `defer` | no: their end would move |
| yields a number | no: there is nothing to release |
| is an arm that yields a name from outside it (`HirBlock::yields_a_name_from_outside`) | no: that name already owns the value |
| is an arm of `?:` or of `match` whose value goes to a name | yes, with the choice around it (`HirExpr::fills_a_name_in_an_arm`) |
| runs on one path only anywhere else, or behind an operand that keeps its place | it stays where the value stands |

An arm may also build its object over ordinary statements. Read closed, the block gives away an
object no statement gives to `n`; opened, it ends with a store
(`own_arg_temps/given_by_an_arm.rs`):

```text
 let n = match c { 1 => new Node(1), _ => { let a = new Node(2); a }, };

   let n : Node;
   match c { 1 => { n = new Node(1); }, _ => { let a = new Node(2); n = a; }, }
```

Only an object or a buffer is stored this way: `drop_insertion` releases either whichever arm
ran. An enum given by an arm stays whole.

An arm that names its object, and `n = match …` over an object `n` already holds, end as the
same `if` would: the walk of `drop_insertion` meets the store of each arm in its own block
([`drop-insertion/reclaim.md`](drop-insertion/reclaim.md)).

One form is still kept to the end of the program: `{ let a = new i32[5]; …; a }` has the shape of
an array literal, so it stays closed.

`memory::arm_ends` writes the choice around the arms, here and for a returned choice
([`returned_choice`](overview.md#returned_choice)). A `match` an arm of which hands out what its
pattern bound stays whole: taken by a statement, that payload would still be the enum's.

Guards, under `tests/samples/compile_pass/`:
`memory/an_object_built_in_a_match_arm_is_released.axle`,
`memory/an_object_received_through_an_inline_catch_is_released.axle` and
`exceptions/inline_catch_spare_object_released_once.axle`, which counts the runs of `drop()`.

## Inside a `defer`

A deferred statement runs at each way out, so its names are declared inside it:

```text
 defer look(new Node(7));          defer { let t = new Node(7); look(t); }

 at run   body ─► way out ─► t = new Node(7) ─► look(t) ─► release t
```

Guard: `tests/samples/compile_pass/memory/an_object_made_in_a_deferred_statement_is_released.axle`.

## The index of an emptied slot

`drop a[i]` releases an object and writes `null` in its slot, so the array's own release, or a
second `drop`, finds nothing there. That spells the slot twice. An index that acts, may trap or
reads memory is given a name first:

```text
 drop a[next()];          let own$operand$7 = next();
                   ──►    drop a[own$operand$7];
                          a[own$operand$7] = null;      written by drop_insertion
```

| The statement | Named when the array is |
|---|---|
| `drop a[f()]` | a local, a parameter, or a field of one or of `self` |
| `return a[f()]`, the element an object | a local or a parameter: the array of a field keeps what it lends |

An index that stores into the array's own name (`drop a[size(a = other)]`) is left as written:
run first, it would make the `drop` read the other array. The slot is then not emptied, and the
decision journal says so.

`HirIndexExpr::can_be_emptied` answers for this pass and for the escape analysis, which runs
earlier and keeps the holder of an emptied slot in its frame.

Guard: `tests/samples/compile_pass/memory/a_dropped_slot_whose_index_is_computed_releases_the_rest.axle`.

## What it declines

A declined shape leaks. That is the safe direction: a name given to a value
another owner releases is a double free.

| Declined | Why |
|---|---|
| a call result that may be one of the call's arguments | it has an owner already ([below](#what-is-not-named)) |
| a struct or an enum behind an operand that pins the order, whether it owns a resource or [a later argument may free what it looks at](#an-object-a-later-argument-may-free) | its name has no null to wait at |
| the operand of `&`, `*`, `++` or `--` | the operand is a place, and a block would hand back a copy of it |
| the arguments of a launch | they are the task's |

Each value left this way is filed in the decision journal as `TemporaryHasNoName`
(`crates/2-sema/axle_sema_passes/src/hir_passes/memory/own_arg_temps/unnamed.rs`).
The report asks the rewritten body the question the walk asks, `owes_release`: a
named value is a read of a local by then and owes nothing, so what still owes is
what leaks. An argument the callee takes with `own`, or a task takes at its
launch, is given and files nothing.

## The value of a store

| The place | Where the names are made | Example |
|---|---|---|
| nothing tells when it is found: a name, or a field or an element of one, that neither the value nor a pointer writes | ahead of the statement | `n = f(make())` |
| it must be found first: its index or its own value is written by the value, or finding it acts | in a block that stands for the value | `d += f(make(d = 5))` becomes `d += { let t = make(d = 5); f(t) }` |

The block keeps the source order and still gives the release a name.

## Views of a shared object, and receivers

`make().get()` and `read(*make())` lend an object through a view: a payload cast over the
handle. The view names nothing. The handle under it is what is named, so its count is given
back at the scope exit. A handle that is already a name keeps its one owner.

```text
 read(*make())          let t = make();  read(*t)
      ▲ the view                 ▲ the handle, released at the scope exit
```

The receiver of a read is the same position: the read evaluates it first and
nothing names it. The walk treats it as argument 0 of a method (`Operand::receiver`).

| Source | HIR | Released at the scope exit |
|---|---|---|
| `make().n` | `let t = make(); t.n` | the object |
| `row(4)[i]`, `row(4).length` | `let t = row(4); t[i]` | the array |
| `source.get().cells[i]` | `let t = source.get(); t.cells[i]` | the count the getter handed back |

The read itself stays a view into the named value.

## A handle the call may release

An argument is lent: the caller raises no count for it, because its own place outlives the
call. A name does. A field or an element does not promise it, since the callee may store
over it, and the store gives back the only count.

```text
 fn replace(mut h : Holder, n : Shared<Node>) : i32 { h.node = share new Node(2); return n.v; }

 replace(mut h, h.node)       h.node ──► Node 1   count 1
                              the store gives it back: count 0, freed, then `n.v` reads it

 let t = h.node;              h.node ──► Node 1   count 2
 replace(mut h, t)            the store gives one back: count 1, `n.v` is right
                              t gives the last one back at the scope exit
```

| Lent | Named | Why |
|---|---|---|
| `h.node`, `h.slots[i]` | the handle | the callee may store over the place, or release what holds it |
| `h.node.leaf`, the receiver of `h.node.cut(mut h)` | `h.node` | the object read through the handle lives as long as its count |
| `n`, `n.leaf`, `n` being a local or a parameter | nothing | the name has a count of its own |
| `h.node.v`, a number | nothing | it is copied before the call |

A word access (`setU32BE(self.data, 0, self.swap())`) lends nothing: it looks for its buffer
once its arguments are evaluated, and writes into the one the field holds by then
(`HirCallTarget::reads_at_use`). The buffer and its length wait for nobody and take no name.

A count is taken only when something releases an object between the read and its use
(`HolderDuringUse`):

- the callee, or any function it runs (`CallerReach::call_releases_a_holder`);
- an operand evaluated after this one: `f(h.node, swap(mut h))`
  (`CallerReach::evaluation_may_free`).

Storing a number, a string or an array of either releases no object, so a method that only
updates such fields is called on the field directly. A body the call cannot name (a trait
method, an override, a function value, a native that parks the task) may release anything.

A **plain** object has no count to take. It is named when a later argument may free it
([below](#an-object-a-later-argument-may-free)).

### A name given to what a handle keeps alive

A `let` has the same problem for longer: the name may be read until the scope ends.

```text
 let l = h.node.leaf;           h.node ──► Node 1 ──► Leaf      count 1
 h.node = share new Node(2);    count 0: Node 1 is freed, and its Leaf with it
 read(l.v)                      reads freed memory

 let t = h.node;                h.node ──► Node 1 ──► Leaf      count 2
 let l = t.leaf;
 h.node = share new Node(2);    count 1
 read(l.v)                      right; `t` gives the last count back at the scope exit
```

`Binder::hold_viewed` names the handle ahead of the `let` when all of these hold:

| Question | Held when |
|---|---|
| May the function release an object some place holds (`CallerReach::may_release_a_holder`)? | yes |
| Where is the handle? | in a field or an element, or in a name the function stores over |
| What is the value? | an object, an array, a text: a number is copied, and a handle takes a count itself |
| Does the function hand the name out, itself or through a copy (`let m = l; return m;`)? | no, or the view may be lost while the name lives (`ViewLife::may_release_a_holder_under`) |

The last question has a price. The exit cannot give back the count of an object the
caller goes on reading, so a handle held for a name that leaves is never released:

```text
 fn take(mut h : Hold) : Leaf {
     let l = h.node.leaf;             left as written    held
     h.node = share new Node(2);      Node 1 is freed    Node 1 keeps one count
     return l;                        the caller reads   the caller reads `l`;
 }                                    freed memory       Node 1 is never freed
```

A function that hands out a view nothing takes away (`h.reset(); let l = h.node.leaf;
return l;`) pays nothing: the handle still stands in its place.

A name declared earlier, or given one of several values, meets its handle on some paths
only. The handle's name then waits at null, and each path fills it:

| Source | HIR |
|---|---|
| `l = h.node.leaf;` | `l = { t = h.node; t }.leaf;`, `t` declared where the body begins |
| `let l = c ? h.node.leaf : d;` | `let l = c ? { t = h.node; t }.leaf : d;`, `t` declared ahead of the `let` |
| `l = c ? h.node.leaf : d;` | the same arm, `t` declared where the body begins |

A path that gives another value leaves `t` at null, and releasing a null frees nothing.
A second turn of a loop gives back the handle of the turn before.

A `for` over an array is covered by the same rule, being a loop over
`let x = array[i]` by then, with the array itself bound to a name.

## An object a later argument may free

Arguments are evaluated in order. A plain object, an array or a text read out of a field is only
a look at it, and a later argument may store over that field:

```text
 join(h.part, h.replace(8))       h.part ──► Part 7
                                  `replace` stores Part 8 and frees Part 7
                                  `join` reads freed memory

 let t = h.part;                  t ──────► Part 7
 join(t, h.replace(8))            the store leaves Part 7 alone: `join` reads 7
```

The name owns nothing. A field that a name may still look at is refused its release at the
store ([`drop-insertion/reclaim.md`](drop-insertion/reclaim.md)), and an argument that is
already evaluated is a look no name shows. The price is the one `let p = h.part;` pays: the
object or the array the store displaces is not released, and neither is what any other store
into that field displaces, in the whole program. A text is released all the same.

`Binder::holds_of` gives each operand one answer:

| `Hold` | The operand | Named |
|---|---|---|
| `Nothing` | nothing is freed before its use, or it is a copy, or taken over by the callee | as the rest of this page says |
| `ItsHandle` | is read through a counted handle that a place holds | the handle |
| `Itself` | is a plain object, an array, a text or a struct that a place holds, and a later operand may free it | the operand, and the handle it is read through |

| The first argument | A look at a stored object |
|---|---|
| `h.part`, `h.parts[i]`, `c ? h.part : other` | yes |
| `h.look()`, a call that may hand back one of its arguments | yes |
| `h.numbers`, `h.text`, `h.row.numbers` | yes |
| `new Part(1)`, a local, a number, a struct of plain data | no |

Two questions are asked of a later operand, since a look can be lost to more than a handle can
(`Freed`, `caller_reach/field_writers.rs`):

| The question | Yes for a store into a field, a slot or through a pointer of | Asked for |
|---|---|---|
| `Freed::Object` | an object, or what may hold one | a counted handle |
| `Freed::Storage` | those, an array of numbers, a text | a look |

A store over a name frees what the name had alone, and answers no to the second.

The operands of `==`, of an index and of a concatenation are looks too. A concatenation reads its
parts once all of them are evaluated:

```text
 h.text + h.rename()              h.text ──► "five"
                                  `rename` frees "five" and stores "nine"
                                  the join reads freed memory

 let a = h.text;                  a name that looks at "five", which no store frees then
 let b = h.rename();
 a + b                            both are read while they live
```

A store the callee does itself (`swap(mut h, h.part)`) needs no name here: the parameter that
received the part is already a name for it, in the body where the store stands.

Guards: `own_arg_temps/held_objects_tests.rs`,
`tests/samples/compile_pass/memory/an_argument_whose_field_is_replaced_before_the_call_stays_readable.axle`,
and `tests/samples/compile_pass/memory/a_text_replaced_by_a_later_argument_stays_readable.axle`.

## What is not named

A call result that is a view of one of the call's own arguments
(`peek(cell.view())` over an accessor returning a field) has an owner already
and is not named. A strong `Shared` result is the exception, since a getter
hands back a count of its own.

A handle a lambda captured (`() => view.read()`) is a name of its own: the
environment holds the one count, and a call that named it again would lower that
count each time the lambda runs
(`tests/samples/compile_pass/memory/a_captured_handle_outlives_every_call.axle`).

A call statement whose value it discards is the same position with nothing
around it (`make();`), and its result is named too.

A launch statement is named for its handle (`spawn work();`), whatever the task
returns. The task runs to its end either way. The name is what the cancel of an
unread handle is filed against
([`handle-space.md`](../../concurrency/handle-space.md)), and that cancel is what
has the runtime release the result. The name lives in a block of its own, so the
handle is given up right after the launch.

## The temp

The temp is given the argument's own type and span, so the release filed against
it has the same shape the analysis files for a `let`-bound value: the point is
naming, not changing what the teardown does.

## See also

- [`drop-insertion/ledger.md`](drop-insertion/ledger.md) — where the release of the named temporary is filed.
- [`../../memory/runtime/destructors.md`](../../memory/runtime/destructors.md) — what that release runs.
