# ownership — the memory workstream, and how to resume it

**What it is.** The workstream spec of `fix/perf-and-leaks` (base `068a26272b`): what is
decided, what remains, what is left on purpose, and the traps already paid for. It lives
here while the work is open and leaves with it. Nothing here is cited in code or a test.

| Companion | Holds |
|---|---|
| [`ownership-delivery.md`](ownership-delivery.md) | the re-cut of the branch, the merge requests, commit ↔ issue, the changelog draft |
| [`audit/reviews/2026-12-29-ownership-branch/`](../audit/reviews/2026-12-29-ownership-branch/README.md) | the evidence: review reports, their verdicts, every program that still leaks with its count |
| [`object-sharing.md`](object-sharing.md) | counted sharing, which several leaks below wait for |
| [`docs/internal/sema/ownership-engine.md`](/docs/internal/sema/ownership-engine.md) | the design as it stands |

A number `a/b` below is blocks allocated / blocks freed at `-O 0`, as `--alloc-stats` prints them.
Most were measured while the branch moved: **measure again before working on one**.

---

## 1. Decisions

### Taken by the owner

| Date | Decision |
|---|---|
| 2026-12-28 | Redeclaring an inherited field with another type stays refused (E0003) |
| 2026-12-28 | A constant shift that leaves its type is refused; `void` is refused as a type of value |
| 2026-12-29 | **Lots 8 and 9 leave this branch** and go to later merge requests: it is already too big to review |
| 2026-12-29 | The branch history is cut again by subject at the end, never replayed commit by commit |
| standing | No push, no PR, no issue closed without being asked. No new syntax without a yes |

### Waiting for the owner: do not act before an answer

| Question | Options |
|---|---|
| #720, `*p` on a `Shared<Class>` | **A** (recommended): `read(*p)` lends the object for the call, like `p.cost()`; reuse the `SharedPayload` view, refuse `own`, store and return. **B**: refuse `*p` with a clear error |
| #563 and the rest of #680, `new` on a struct | Proposed: `Rect { … }` creates, `share Rect { … }` shares (E0789 lifted only for a literal just written), `new` is for classes. Changes the contract sample `shared_struct_handle_calls_methods.axle` |
| Closing #47, #58, #64 with a comment | yes / no |
| A comment on #594: free functions, return types and recursion are affected too | yes / no |
| Deleting the ledger entries the branch settled (§3) | yes / no: another session wrote them, uncommitted |
| `chore/gates-in-rust`: more gates and fixtures moved into Rust, on its own branch | yes / no |
| `fixes-sema`, `fixes-codegen-tools` and their two worktrees: delete? | yes / no |
| Closing #532, #534 | yes / no |

---

## 2. State of the plan

| Lot | Subject | State |
|---|---|---|
| 0–6 | grave defects, reviews, HIR, journal, provenance, take/lend/look, one place type | done; the reassigned frame array (`a = [..]`) still owes its journal line |
| 7 | how to release, and the final verifier that refuses | **near its end**, §4 |
| 8 | nothing computed twice | later merge request, §5 |
| 9 | runtime and optimisations | later merge request, §6 |

---

## 3. Ledger entries and their issues

| Entry | Issue | State on the branch |
|---|---|---|
| §1255 | #644 | settled: find the commit, cite it |
| §1256 | #622 | settled |
| §1257 | #651 | probably `7676b54b0f` |
| §1258 | #599 | settled |
| §1259, §1260 | #645, #646 | settled |
| §1261 | #647 | `3eff64e7dc` |
| §1262, §1271 | #583, #601 | already closed |
| §1263 | #594 | **open**; cause: `preregister_signatures` resolves in silence |
| §1264 | #650 | `3eff64e7dc` |
| §1265 | #649 | settled |
| §1266, §1267, §1270 | #682, #683, #685 | settled |
| §1268 | #684 | **open** |
| §1269 | #558 | settled |
| §1272 | #686 | settled |
| §1273–§1280 | #687–#694 | **open**, features and diagnostics |
| §1281 | #720 | **open**, waits for the owner |
| §1282, §1283, §1284, §1286, §1290 | #711, #712, #713, #714, #715 | settled |
| §1285, §1288, §1289 | none | settled, no issue of their own |
| §1287 | #718 | settled |

---

## 4. What remains in Lot 7

Rule since 2026-12-29: on this branch, only what **crashes or corrupts memory** is still
fixed. A leak becomes an issue.

Rows 1 to 3 therefore wait for a later merge request. The node a list pop takes off still
leaks (`Decline::PartGivenAway`): emptying its `next` first would let it be released.

| # | Work | Notes |
|---|---|---|
| 1 | #654: strings of a `string[]` carried by an enum variant | needs a stamp saying whether the array owned its strings |
| 2 | #416: tie `ReleaseOwner::Counted` to `ClassSharing` | one corpus test, red when the `Counted` arm of `axle_sema_ownership/src/decide/rules.rs` goes, with a floor like `release_owner_verifier.rs`. `ClassFacts.sharing` is read by no release decision today: decide what to pin, or write why not. The other half (slot drop kinds ↔ decoders) is done |
| 3 | Journal the holes of §8 | with Lot 8: every one leaks, none frees twice. A hole is stamped and journalled, never silent |
| 4 | Replay every probe folder, compare the IR, measure text memory | commands in the evidence folder |

---

## 5. Lot 8 — nothing computed twice (later merge request)

### The big rebuilds

**Measure before sharing one.** `OwnershipFacts::build` is asked about twenty times per build
(#216, #444), and all of them together are about 3 % of sema on a program of 12 600 lines: `param_keeps`
stamps what each body keeps, so only the first builds read the bodies. A hand-off between two
passes would cost more to read than it saves. The time is in `drop_insertion` and
`relational`, near half of sema between them, and both grow a little faster than the program.

**The other tables cost less than the plumbing that would share them.** Clocked on a generated
program of 23 100 lines (700 classes behind a trait, 700 with a destructor), sema 247 ms:

| Table | Builds | All of them |
|---|---|---|
| `OwnershipFacts` | 19 | 20.8 ms, the trait rows it builds included |
| `TraitRows` | 31, of which 19 inside the row above | 9.7 ms |
| `CallGraph` | 4 | 6.3 ms |
| `DtorIndex`, `destructor_classes()` | 25 | 3.4 ms |
| `CalleeReturns` | 6 | 1.9 ms |
| `CtorIndex` | 9 | 1.3 ms |
| `ResultSources`, `CallerReach`, `CleanMoveIns` | 6 | 0.9 ms |

Each stays where it is asked. What is left to gain is in `drop_insertion` (89 ms), which grows
with the program: 19.5, 39 and 89 ms for a quarter, a half and the whole of it.

Also matching: #19 #20 #340 #375 #389 #395 #445 #579 #629.

### Cleanups confirmed in the code

| Subject | What to do |
|---|---|
| `Walker` | 68 fields, `handle_stmt` over 150 lines with an inner `_`: split by question |
| Relational `eval` | one 365-line match: a function per arm |
| The spine of a statement | asked five ways |
| Call results | `CallMoves`, `TakenFields`, `CalleeReturns` are imported by the escape pass out of `drop_insertion` → a `memory/call_results/` folder |
| `string_array_release` | runs outside the schedule table; declines in silence |
| Trait contracts | walked four ways (`param_passing/{lend,stamp}.rs`, `read_only.rs`, `bound_dispatch.rs`) |
| `hands_over`, `owes_a_release`, `release_of` | several functions of one name with different meanings |
| `arrays_named_by` | two meanings (`array_aliases.rs`, `elem_disqualifier/parts.rs`) |
| `ElementClassFacts` | built by hand in `slot_tables.rs` and `owned_releases.rs` |
| `T[N]` by address | asked three times in codegen: stamp it |
| `inline_fields` | should carry the child class (schema bump) |
| `HashMap` and `HashSet` | the table engine is written twice in `.axle` |
| `closeable_check` | an unsettled loop blames every owed resource of the function; a `while (p != null)` exit is not read as null |
| Two splicers, two "fresh temporary" helpers, two integer evaluators | one each |
| `own_param_binding` | clones the function once per parameter |
| `synth_destructors` | a class with no function gets the ROOT crate in silence; `run` does eight jobs |
| `requires` of `owning_tuples` and `returned_choice` | empty, while their comments claim an order |
| `final_exit::misdeeds` | merges two refusals in one answer |
| Names read as `Place` | `FieldHolder`, `PlaceRoot`, the private `Place` of `lent_result.rs`: say which place |
| Copied names followed by hand | `LocalWrites`, `one_tier::follow_the_names`, `DepartureKinds::inherit_through`, `given_by_an_arm::Copies`, `null_start::made_by`, `lent_results::Scan` |
| Binders of a `match` arm | walked by `StorageNames::bind_binders`, `Scan::note_binders`, `PatternBinders` |
| `!`, `&&`, `\|\|` of a null test | walked by `null_tests`, `type_propagate`, `bounds::propagate` |
| Bodies behind a trait slot | expanded by `kept.rs`, `released.rs`, `aliases.rs` and `bodies_run_by` |
| "The only value returned" | `sole_returned_value` could serve `trivial_return_expr`, `returns_only_null`, `returns_only_constant` |
| Free buffer predicates | `owns_its_slots`, `is_fresh_buffer`, `allocates_fresh_buffer`, `is_filled_by_its_callee`, `is_returned_by_a_producer` |
| Probably dead | `rebound_shared_params.rs`, part of `caller_owned_params.rs`: E0004 refuses to reassign a parameter. Prove it, then delete |
| `ElementReclaim::prove`, `unzeroed_alloc/local_uses.rs`, `safe_nav.rs` | too long to read: named steps |
| Lints | `bare-id` does not see slices nor every HIR domain; `hir-shape-free-fn-in-sema` has a ceiling to lower |

Every finding, with its place and its verdict, is in the evidence folder. Findings of the
three oldest reviews survive only as the lines of this file.

### Kept apart on purpose

- "may be" and "is exactly" the same place; the purity key of `realloc`; `FieldSlot`; the relational `Place`.
- `Backings` and `Reach` stay generic engines; `CalleeWrites` and `CallerReach` answer two questions.
- The escape walk (`NoPremises`), `branch_owner`, `string_array_release`, the element refusal of `ArrayRepeat`/`ArrayConcat`, the FFI string table.
- Two answers of the stack class, `i64` against `i32` casts, the D6 and D7 differences of the plan.

### For the owner to edit, not us

- `CONVENTIONS.md`: CONV-018 says the sibling module form exists once, the tree holds six; the CONV-002 whitelist lists seven files, the lint has eight.

---

## 6. Lot 9 — runtime and optimisations (later merge request)

- #630, what is left: the wait expires and the task may return a part of the object it was lent
  (`await (spawn child(new Holder(5))).timeout(5)` with `return b.node;`). Nobody releases the
  object, 2 allocations and 0 frees. The awaiter is gone, and the task cannot release the object
  under the part it resolves to. The result nobody takes has to carry its owner: the release of
  `SpawnResult::Handed { unclaimed }` would name the argument, not the value.
- Optimisations measured and left as they are: #175, #322.
- A null-checked release at the first store into a buffer just made, or over a null start, is useless.
- LLVM: the cost of `REVECTORISE_TAIL` (§1247), redundant pass runs.

---

## 7. Leaks still open, by cause

The programs and the counts are in the evidence folder. Grouped by what would fix them:

| Cause | Shapes |
|---|---|
| Waits for counted sharing ([`object-sharing.md`](object-sharing.md)) | an object under two owning names: `alias`, `both`, `chosen`, `keep`, `later`; most samples of #610 |
| A part taken out keeps the whole | a field or payload returned out of a local holder; a handle's view returned (`retview` 4/0); `return g[1][0]`; `mirrored(own all, …).v`; the head taken off a list |
| A holder that leaves keeps what it names | an array returned from an accessor; `let k = g`; an object given to a constructor that keeps it (`localout`, `ctorlocal` 2/0) |
| A choice with a new value on one arm | `c ? a : new T[n]` stored over a field; `choice` 3/2 and 5/4; two arms, then `return` (`let p = c ? a : b; return p;` 40/0) |
| A new object in an operand, then a raise | #672 leftovers: choices, a row of an array of arrays (8/6), a literal in a `match` arm (4/2), `arr` 3/2, `arg` 6/5 |
| An own argument, then a raise | #671 and #674 leftovers: `refilled` 3/2, `arm` 6/4, `arraylit` 10/2, `structlit` 6/2, `elem` 14/6, `field` 10/6, `pinned` 10/6, `pair` 6/2 |
| An `own` parameter given away on one path only | under a second name (`let d = c; if (k) { return eat(own d); } return d.v;` 1/0); to a `spawn` (`if (k) { return await (spawn g(own c)); } return 0;` 1/0); the caller of a function that eats it or returns it (`if (k) { eat(own c); return new C(9); } return c;`) never releases the result |
| A `T[N]` literal as an argument, #726 | `look2([made(1), made(2)])` 4/0: it needs a name in `own_arg_temps` |
| A slot overwritten while somebody may read, #727 | an array lent to a function or a task (8/6), an array walked by its own loop, a slot of an array of structs (9/6), a local `string[]` |
| Fixed arrays in fields, #726 | a replaced slot or array of a `T[N]` field; `T[2]` and `i32[][]` given to a constructor (6/0, 9/3); `i32[][2]` rows; `string[2]` fields (#663) |
| Texts | a `string` field of a class; `string[]` in an enum (#654); other shapes of #576. **Not counted by `--alloc-stats`**: measure peak memory |
| Writes through a `mut` parameter | the object displaced in a tuple, a struct or a `T[N]` (`DisplacedOwnerUnproven`) |
| Loops and tuples | `h.a = c ? t : new` in a loop; `let p = Pack { n: c ? t : new Node(i) }` in a loop 2/0; a tuple stored over a `mut` tuple 5/4 |
| Accessors, #727 | `var c = s.get(); c = new Card(…); h.one = c;` 15/12; a local owner whose accessor result is stored (15/3) |
| Exceptions | a constructor keeping `e.message` keeps its exception (6/0); an exception that owns an array field |
| Tasks | `awaitdrop`, `awaited`, `eithera` 3/1; `eitherb` 5/1; `copyloop` 4/2; `cancel_part` 3/1; `share_part` 6/3; a task dropped while parked after `let b = a; a = new …` 2/0 |
| Match binders | `e_twin`, `h_twin`, `for_twin`, `let_twin` keep the holder when an arm returns a new object; `field`, `slot`, `tern` |
| Older issues with shapes left | #561, #20, #626 rows 4–7, #586, #17, #594 |

`FrameEscapes` seeds neither the arguments of `new` nor those of `super`.

---

## 8. Holes accepted, to journal or document

- Coroutine drop flags; members selected by a value; sites under the catch clause of an inner `try`.
- An `own` parameter named by `drop`; an `own` array parameter; an `own` parameter of a coroutine; an alias of an `own` parameter; an `own` parameter inside a struct literal field.
- `string[N]` fields; the refusals of `string_array_release`; a function result not proven fresh because a local is parked.
- `Claim::Unproven` outside a recorder; the releases of destructors and coroutines.
- A value that reaches its object through a call (`a.me()`) is not followed by the "given and lent in one call" check. Names read out of a slot or an accessor are not followed after a gift. Both are documented.
- The binder shapes `o_twin`, `st_twin`, `let_arm`, `looped`, `nested`, `ae_twin` leak instead of reading freed memory: the safe direction.
- `{ let a = new i32[5]; …; a }` stays closed (`own-arg-temps.md`).

To check: `arguments_whose_text_is_in` for returned aggregates, `i64[][]` slots and
spawned arguments after #721?

---

## 9. Must stay right

Each of these was broken at least once. Replay them after any change to a store or a look.

```text
let d = self.items; d[0] = other.obj;
let k = arr[i]; arr[i] = new Node(); return k;
let t = h.f; h.f = new X(); return t;
var v = h.part; drop h; return v.value;
a[0] = b[0]
for (item of self.items) { self.kept = item; }      stays a leak
self.head = first.next;                              the rest of the list lives
return [ held(h) ];                                  the array carries lent objects
```

- In doubt, keep a leak, never a double free.
- A probe for a text released too early allocates several texts of the same size, still alive, before it reads the kept one.
- In `main` everything may live on the stack and hide a double free: put the store in an `@inline(never)` function.
- A function that returns `h.kids[0]` disqualifies the whole field: watch for it in fixtures.
- Exit codes: `127` double free reported, `3221226505`/`3221226356` heap corruption, `3221225477` access violation, `2147483651` trap.
- Do not extend `refcount_balance` to classes before the `Counted` link of §4 exists.

---

## 10. Diagnostics that mislead

Filed: #728 (`bool[]` literal of calls), #729 (`null` and narrowing), #730 (array literal to `T[]`),
#731 (`drop` then `continue`, `break` in a `catch`, `-1` pattern, statement `match`), #732 (seven
messages), #4 (two generic classes that name each other). The other rows have no issue.

| Program | What is wrong |
|---|---|
| `drop` then `continue` | E0506, but not for `break` |
| `s.held = own n`, `own c ? t : x` | E0795 speaks of the wrong thing |
| E0798, E0793 | name `Box::__ctor` |
| `new Shared<T>(…)` | "Unknown type `Shared`. Did you mean `Shared`?" |
| `ArrayList<UserClass>` as a parameter or field | E0014 |
| `n == null ? 0 : n.v` | does not narrow; nor does a store of a new object |
| `match` arms `null` then `Node`; `cond ? new T : null`; tuple literals | no widening to a nullable |
| Two literals of different sizes in a choice | refused where a `T[]` is expected |
| An array literal given to a constructor's `own T[]` | refused, accepted by a function |
| A struct pattern that binds every field | said not to cover every value |
| A statement `match` with arms of different types | refused though nobody reads the value |
| E0001 on `Node[2]` | "a struct or an enum that owns memory" |
| `break` in an inline `catch` handler | "gives no value" |
| `Level::Full.name()`, a `-1 =>` pattern | refused |
| E0502 | refuses `h.n = c.item` of a local, not `h.n = a[0].item` |
| E0505 | a choice that gives an outer name away in a loop is not refused, the plain store is |
| A failed import | followed by "Undefined function" |
| A string with an escape inside `"${…}"`, the pattern `S { x }` | cascades of errors |
| `Shared<T> \| null` in E0737 | printed without parentheses |
| `a ?? b ? c : d` | parses as `a ?? (b ? c : d)` |
| `f32x32`, `i8x2` annotations | accepted |
| `bool` array literal built from calls | fails in codegen |
| Two generic classes that name each other | "Class `B` is not generic" |

---

## 11. Small leftovers

- `shared_block_trace.rs` is flaky. `writeTextTo` may throw twice. A `defer` that raises while unwinding.
- Tests wanted: the default of `param_keep`; `UnfollowedUses`; the join of `Keep`; the drop kinds seen red by breaking a decoder.
- Looks fixed or stale: `optimisations.md` §2.3, `refactor.md` naming `dataflow/forward.rs`, §174, #43, #39, #40, #51, #560, #200.
- E0283 reported twice (#652): `receiver_mut.rs` also runs over the machine clone.
- `lower_free` asks `is_dynamic_array()` of the operand type (#375).
- An unreachable float arm in `pattern_lower.rs`; direct callers of `slot_in_entry` emit no lifetime markers.
