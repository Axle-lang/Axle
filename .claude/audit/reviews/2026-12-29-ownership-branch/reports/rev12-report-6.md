# rev12 report 6: codegen, runtime, stdlib, tools, lints, docs (sema and memory pages)

Read only. Nothing in the repository was changed. Base 068a26272b, branch fix/perf-and-leaks, reviewed as one raw diff.
Scope read: part-6.diff hunks in codegen (drop_enum, calls, bind_params, exceptions/dispatch, receiver, null_guard,
callable, args, thunk, gep, hash/cmp3/sortkey/abi64_map), the new llvm-kernel TagRoutes, runtime result_drop and its
tests, stdlib handles.rs and server_socket.rs (the parts that touch ResultDrop), the internal lint passes
hir_shape_free_fn_in_sema and bare_id, the refcount nullability integration test, and the sema/codegen pages that
describe the same code (lowering-stamps, unwind, codegen lifecycle, dynamic-arrays, element-cleanup-walk).

### 1. The static-array ABI is decided from the TYPE in three codegen places, and the sema stamp it is meant to read is ignored for arrays
- Where: `crates/3-codegen/axle_codegen_lowering/src/types/callable.rs:59` (`crosses_as_address`:
  `self.passing.is_through_pointer() || self.ty.is_static_array()`); `src/expr/args.rs:237` (`lower_arg`:
  `if arg.ty.is_static_array() { return array_arg_pointer(...) }`); `src/concurrency/launch/thunk.rs:290`
  (`target_abi_args`: `if !arg.ty.is_static_array() { return Ok(*value) }`). Sema side: `hir_passes/dispatch/param_passing/stamp.rs:127`
  (`Admission::Arrays => p.ty.is_static_array()`), and `read/parameter.rs`.
- What is rotten: the caller decides how an argument crosses by the ARGUMENT's type, the callee's signature by the
  PARAMETER's type plus its stamp, and the spawn thunk by a third type test. The stamp `ParamPassing` is the sema
  verdict for a parameter, but for a `T[N]` the codegen signature says `ptr` whatever the stamp says (a `ByValue` stamp
  on a static array, which `stamp.rs` produces when the function is not admitted, is silently overridden). The comment
  at `args.rs:229` ("see param_abi_type for why") points at a codegen type mapper as the place where the policy lives.
  `bind_params.rs` then re-reads the stamp in `slot_over_storage` (`read::parameter::passing(p).is_through_pointer()`)
  after `crosses_as_address` already decided, so the question "by address?" has two readers in one file.
- Why it will hurt: the day sema stops admitting an array (a launched function, a trait contract, a new
  `Admission` row) the stamp says `ByValue` and the codegen keeps passing a pointer: caller and callee agree only because
  both ask the same type predicate. A third reader (a new call lowerer, a thread entry) that forgets the rule passes an
  aggregate and the callee reads a pointer. This is exactly the drift CONV-001 forbids.
- Do this instead: sema stamps the convention on the parameter AND on each call's argument (or a single
  `ParamPassing::ByArrayAddress` value that the stamp writes for every static array it admits), and codegen reads
  `passing` only. `crosses_as_address` becomes `passing.is_through_pointer()`; `lower_arg` takes the callee's parameter
  passing (the call already knows its callee), and the thunk reads the same stamp. Delete the three `is_static_array()`
  calls from codegen.
- Kind: LAYER (with a latent BUG). Size: OWN COMMIT (sema stamp + codegen readers + the sample that pins the arrays).
- Checked: opened stamp.rs:88-135, callable.rs:42-70, args.rs:229-256, thunk.rs:274-298, bind_params.rs whole,
  gep.rs:285 (different question: inline vs dynamic GEP, legitimately a type question). Certainty 75%.

### 2. A `Shared` enum payload is null-tested twice on the same pointer, and the second test is documented as the only one
- Where: `crates/3-codegen/axle_codegen_lowering/src/stmt/drop_enum.rs:172-190` (the `NullGuard::open` around
  `emit_payload_release`) and `drop_enum.rs:213-225` (`emit_shared_dec`, doc "The slot is null-guarded whatever the
  type says", calls `emit_refcount_dec_with_drop(..., PointerNullability::MaybeNull)`), which opens its own guard
  in `alloc/refcount/dec.rs:241` (`open_dec_null_guard`).
- What is rotten: for each `Shared` payload the same `sv` is compared to null by the outer guard, then the inner
  `emit_refcount_dec_with_drop` compares it again and branches again. The inner test can never be taken, since the outer
  one already skipped the null. The two docs both claim the guard, so a reader who removes one believes the other is
  the only protection.
- Why it will hurt: nothing breaks today (LLVM folds the second compare), but every `Shared` enum teardown carries a
  dead diamond in the unoptimised IR and the `-O0` shape tests pin it. The next person who moves the outer guard
  (for example to cover `Weak`) reasons from a comment that says the inner one protects them.
- Do this instead: pass `PointerNullability::NonNull` from `emit_shared_dec` (the outer guard is the single test, and
  the payload pointer is already proven non-null inside it), and say once, on `lower_drop_enum_payload`, that every
  payload is null-tested there. Fix the `emit_shared_dec` doc to match.
- Kind: DUPLICATE / UNREADABLE. Size: FIXUP (no behaviour change; IR loses one branch at -O0, the shape test
  `refcount_nullability.rs` only asserts the Shared-without-nullable case so it stays green; check
  `payload_binder_move_ir.rs`).
- Checked: drop_enum.rs whole; dec.rs:233-260; null_guard.rs whole; findery `similar` on the null guard. Certainty 85%.

### 3. The `SLOT_DROP_*` vocabulary is written by hand in three crates, and the runtime decoder would leak a new kind in silence
- Where: `crates/0-base/axle_hir_core/src/verdict/memory/release/frame_drop.rs:219-226` (`SlotDropKind::abi_discriminant`,
  three arms); `crates/3-codegen/axle_codegen_lowering/src/concurrency/frame/drop_table.rs:56-73` (`SlotRelease::abi_discriminant`,
  a second match that repeats the three and adds `Array`, `JoinCollector`); `crates/4-runtime/axle_runtime/src/concurrency/result_drop.rs:56-77`
  (`ResultDrop::from_abi`, six arms and `_unrecognised => Self::None`), and `concurrency/coro/types.rs:48-56` (`SlotDrop::from_abi`).
- What is rotten: the constants live once in `axle_common::abi/mod.rs:209-232`, but the mapping from a constant to a
  release is spelled in four matches. The runtime's decoder ends in a wildcard, so a `SLOT_DROP_*` added to
  `axle_common` compiles in the runtime, is decoded as `None`, and its value is never freed: no compile error, no
  test. The only tests are `coro/tests.rs:599` (an unknown number decodes to nothing) and `frame_drop.rs:251` (three
  codegen-side constants equal the ABI). Nothing asserts that every `SLOT_DROP_*` constant decodes to a non-`None`
  release, and the runtime is never told it has to answer for each one.
- Why it will hurt: the next release kind (a `Native` frame slot, a `Trait` slot) is added in codegen and sema, the
  runtime keeps compiling, and the program leaks on every coroutine teardown. The wildcard is the reason nothing
  breaks.
- Do this instead: one table in `axle_common::abi` (`pub const SLOT_DROP_KINDS: [i64; 6]`, or a `SlotDropWire` enum with
  `TryFrom<i64>`), `ResultDrop::from_abi` written without `_` over that enum, and a runtime test that loops over the table
  and asserts every entry except `NONE` and `JOIN_STATE` decodes to a releasing variant. Codegen's `SlotRelease` maps its
  variants to the same enum, not to the bare `i64`.
- Kind: DUPLICATE (and a BUG waiting to happen). Size: OWN COMMIT (ABI-adjacent; touches runtime, codegen, sema verdict).
- Checked: result_drop.rs (diff and whole file), coro/types.rs:30-71, frame_drop.rs:146-267, drop_table.rs:41-73,
  abi/mod.rs:185-248, `coro/tests.rs:599-615`. Findery divergence and duplicates legs both pointed at the same
  three sites. Certainty 80%.

### 4. Four exhaustive `HirType` tables in codegen decide how a value is hashed, compared, sort-keyed and encoded across the i64 slot
- Where: `crates/3-codegen/axle_codegen_lowering/src/builtins/hash.rs:68-127`, `builtins/cmp3.rs:88-116`,
  `builtins/sortkey.rs:95-130`, `concurrency/abi64_map.rs:33-121` (`abi64_encoding_of`). The shared questions are
  re-asked inline: `read::layout::is_user_enum` (hash.rs:102, cmp3.rs:92), `wraps_handle_class` (abi64_map.rs:72-98),
  and the three `HirType` variant lists that must be kept in step by hand.
- What is rotten: a codegen lowerer chooses its strategy from the type's variant: "an enum hashes by its tag",
  "a handle class is `i64`", "a trait object is a plain address", "floats are refused". Each table has its own
  opinion about `Nullable`, `Borrow`, `ArenaRef`, `Array{Dynamic}` and `Tuple`. The abi64 table even says
  "Same predicate as the wrapped rows" in a comment, which is the author telling the reader that two tables must agree
  and that nothing makes them.
- Why it will hurt: a new `HirType` variant forces four edits, and the question "does a `Nullable<Enum>` hash by tag or
  by address" has four answers that only tests answer. This is the same drift class as §1, one level up.
- Do this instead: one `ValueShape` classification read from `axle_hir` (a method on `HirType` / `HirProgram`, per
  the house rule that shape predicates live in axle_hir), which says for a type whether it is a tag, a handle word, an
  address, a boxed composite, or refused. The four lowerers match on that enum, not on `HirType`. The ledger already
  holds §552 for hash/cmp3/sort_key; abi64_map is a fourth copy the row does not name (I did not see it in the text
  findery returned, so check §552 before filing).
- Kind: LAYER / DUPLICATE. Size: OWN COMMIT. Certainty 70%.

### 5. The internal lint that is supposed to keep free functions off HIR shapes misses slices, and misses the types that matter
- Where: `crates/7-dev/axle_internal_lint/src/passes/hir_shape_free_fn_in_sema.rs:23-40` (`SHAPES`),
  `:169-177` (`is_shape_reference`), `:129-133` (`asks_only_a_shape`).
- What is rotten: `is_shape_reference` accepts only `&Path` whose last segment is in `SHAPES`. A parameter
  `items: &[HirStmt]` is `Type::Slice` and never counts, although CONV-041 cites exactly `fn names_of(items: &[T])` as
  the thing the rule exists for. A grep over `crates/2-sema` finds about 28 free signatures with a `&[Hir…]` parameter
  (a few may sit in test modules). `SHAPES` also lacks `HirFunction`, `HirCatchClause`, `HirAccessor`,
  `HirEnumVariant`, `HirTryCatchStmt`, `HirIndexExpr`, which are HIR nodes or types by any reading, so
  `fn f(function: &HirFunction) -> bool` in sema is not counted either. The per-crate ceilings then certify the
  count, not the rule: the ceilings are numbers, so a new unlisted question simply does not register.
- Why it will hurt: the rule reports green while the exact shape it names keeps growing. A reviewer who trusts the lint
  (the brief says it is the gate for CONV-041) sees "sema: 192 ≤ 192" and approves another `names_of(&[T])`.
- Do this instead: count a parameter that is `&[X]`, `Option<&X>`, `&Vec<X>` whenever `X` is an HIR name; derive `SHAPES`
  from the `Hir*` types `axle_hir` declares (a `pub struct Hir*|enum Hir*` scan of the crate) rather than a hand list;
  add a fixture with `&[HirStmt]` that must be counted, as the lint's own tests do for the other passes.
- Kind: BUG (lint blind spot). Size: OWN COMMIT (lint plus a re-counted ceiling row). Checked: the full pass file, the
  grep above, CONV-041 text. Certainty 85%.

### 6. The bare-id lint's domain list does not know `ty`, `struct`, `enum`, `closure`, `module`, `arg`, `case`, `const`, `impl`
- Where: `crates/7-dev/axle_internal_lint/src/passes/bare_id.rs` (`DOMAINS`, 13 words). Example the list misses:
  `crates/2-sema/axle_sema_lowering/src/hir_builder/type_def/class_methods.rs:90` (`let mut ctor_index: usize = 0;`,
  a position in the class constructor table that the lint's own doc would count as a position).
- What is rotten: the rule decides "this name announces an HIR id" by a word list, so `ty_id: u32`, `struct_id: u32`,
  `closure_id: u32` pass silently. Today's production code has no such declaration (grep for the combinations found
  none), so the blind spot is latent, but the lint is presented as the enforcement of CONV-016.
- Why it will hurt: the first `ty_id: u32` in a new function is not reported, and the swap `TypeId`/`LocalId` the
  rule exists to stop comes back without a red mark.
- Do this instead: derive the domain words from the id types the crate already declares (`id!` invocations in
  `axle_hir_core/src/ids.rs`) and from `positions.rs`, and add `ty`, `struct`, `enum`, `closure`, `module`, `const`,
  `impl`, `ctor`, `arg` as domains explicitly, with a fixture that must be rejected.
- Kind: BUG (lint blind spot, latent). Size: OWN COMMIT. Checked: bare_id.rs whole, grep for the combinations. Certainty 75%.

### 7. `ResultDrop` was widened from `pub(crate)` to `pub` so a stdlib native could name a variant the ABI cannot name
- Where: `crates/4-runtime/axle_runtime/src/concurrency/result_drop.rs:28-51` (`pub enum ResultDrop`, `Native(fn(i64))`
  with the doc "a word a native minted, such as the handle of a socket"); used by
  `crates/5-stdlib/axle_stdlib/native/handles.rs:101` (`const UNCLAIMED: ResultDrop = ResultDrop::Native(release::<T>)`)
  and `native/net/server_socket.rs:516`.
- What is rotten: the enum is the decoder of the ABI discriminants (`from_abi`), yet one of its variants has no
  discriminant and is built only by the stdlib. "Native" is also the overloaded word of this codebase: the runtime's
  own `native` module, the stdlib's `#[axle_native]`, and the `Native` FFI binding in codegen. The reader cannot tell
  which "native" minted the word.
- Why it will hurt: a codegen author who reads `ResultDrop` as "the list of frame release kinds" adds a `Native`
  discriminant to the ABI and finds it already taken by a different meaning.
- Do this instead: split the two questions. Keep `ResultDrop` (ABI kinds only, `pub(crate)`), and give the stdlib
  a `FutureWord` impl whose release is a plain `fn(i64)` (the `FutureWord::UNCLAIMED` trait constant can carry a
  `ReleaseWord` newtype instead of an enum variant). Rename the variant's doc to say which module mints the word.
- Kind: LAYER / WORDING. Size: OWN COMMIT. Checked: result_drop.rs whole, handles.rs:60-110, server_socket.rs:240-262
  (the `Handed::<LockedSocket>` type is `Mutex<Socket>` and `register_locked` wraps the same type, so no type mismatch:
  I checked that because it looked like one). Certainty 60%.

### 8. The refcount nullability integration test accepts either of two labels where the claim needs one specific label
- Where: `crates/6-tools/axle_cli/tests/integration/refcount_nullability.rs:29-35` (`has_null_guard`:
  `ir.contains("rc.{dir}.null") || ir.contains("rc.{dir}.do")`).
- What is rotten: the guard for a nullable operand emits both labels, so the OR is redundant for the positive test,
  and for the negative test it checks the two labels one by one, which is the right direction. The trouble is that
  "either label" is the reading a future change can satisfy by keeping only the split block `rc.dec.do`, which is the
  work block of the guard and says nothing about the comparison. The doc says the guard is "the `rc.<dir>.null`
  comparison value and its `rc.<dir>.do` split-block label", so the function should require both.
- Why it will hurt: a refactor that renames the compare to `rc.dec.nonnull` and keeps the `.do` block (a real
  possibility in the `labels/ownership.rs:16-24` table) passes the test while the comparison has changed meaning.
- Do this instead: `ir.contains(null) && ir.contains(do)`, or better, count `icmp` on a null constant in the function.
- Kind: BUG (weak test, latent). Size: FIXUP. Certainty 60%.

### 9. Two sema/codegen pages carry narration that the page rules forbid
- Where: `docs/internal/sema/analyses/lowering-stamps.md:386` ("...since the resume function no longer has the signature
  that proof reads"); `docs/internal/sema/transforms/drop-insertion/unwind.md:79` ("...the statement no longer does
  (`unwind/still_owned.rs`)"). The `docs/internal/` pages are timeless by rule (CONV-035 and the "page is timeless" line),
  and "no longer" is the marker CONV-031 bans in comments; the same discipline applies to a page that describes a
  behaviour.
- What is rotten: a reader who meets "no longer" has to know the past to parse the present. The unwind sentence also
  reads as if the statement itself changed, when the walk answers for the statement.
- Do this instead: state the present rule: "the resume function has the signature `ResultProofs` does not read, so
  the machine's stamp carries the answer" (lowering-stamps), and "a statement's operands may raise before it takes a
  name; the edge records what the statement still owns at that point" (unwind).
- Kind: DOC / WORDING. Size: FIXUP into the commit that wrote each sentence. Checked: both pages, the cited files exist
  (`hir_passes/memory/drop_insertion/unwind/still_owned.rs`; `ResultProofs::launched_result_owner` at
  `hir_analyses/memory/launch_result/proofs.rs:268`). Certainty 70%.

### Checked and found sound (do not file)
- The tail-call gate moved from codegen (`fail == FailShape::None && !may_throw`) into sema (`TailVerdict` with
  `may_throw::leaves_a_check`). I checked whether the removed codegen test left a hole: `FailureRecord::Admitted` is
  only set when `f.may_throw()` (`effects/failure_record.rs:70-75`), and `Raises::Maybe` refuses any callee that may
  throw, so the record and the post-call check are covered by sema. The move is the right direction.
- `ResultDrop::Array` release is null-guarded in the runtime and the codegen path (`result_drop.rs:136-143`).
- `Handed<LockedSocket>::UNCLAIMED` and `register_locked` agree on `Mutex<Socket>`.
- `docs/internal/sema/analyses/lowering-stamps.md` names `hir_analyses::thread_result_release` and
  `ResultProofs::launched_result_owner`; both exist. `hir_analyses::enum_teardown` is re-exported
  (`hir_analyses/mod.rs:85`).

### Not finished
- A `doccheck`-style sweep of every backticked `module::path` in `docs/internal/sema` and `docs/internal/memory`
  (823 unique paths, checked by grepping each last segment in `crates/`) was started in the background and had not
  completed when this report was written (task bbbbvw3rh). Its result is not in this report. Do not count it as clean.

### Files of my slice I did NOT read
- Almost all of part-6.diff (67k lines). Not opened: `expr/calls.rs` beyond the tail hunk, `read/*` (except
  `read/function.rs` and `read/local.rs` lines quoted by search), `alloc/refcount/inc.rs`, `dec.rs` beyond 233-260,
  `concurrency/launch/spawn.rs`, `discard.rs` beyond the search hit, `handover.rs`, `exceptions/unwind*.rs`,
  `exceptions/throw.rs` beyond the search hits, `ctx/*`, `labels/*`, `optimization/*`, `vector_builtins/*`,
  `functions/prof_hooks.rs`, `main_prologue.rs`, `aggregates/*` (except enum_ctor hunks not opened), every
  `axle_codegen_llvm_kernel` file except `regions/tag_routes.rs`, `axle_codegen_kernel/*`, `axle_link/*`; runtime
  `ffi/marshal/*`, `concurrency/coro/*` (except types.rs and the io hit), `concurrency/thread/spawn_args.rs`,
  `concurrency/task/*`, `exception/registry.rs`, `simd_dispatch/*`, `axle_reactor/*`; stdlib `axle_tls/*`, the rest of
  `native/*`, `build_modules/*`, `build.rs`; tools `axle_cli/src/build_cache.rs` (only the search hits), `axle_mcp/*`,
  `axle_lsp/*`, `axle_fuzz`, `axle_internal_lint` other than the two passes; `tools/`; the whole of `docs/internal/`
  except the pages named above and the one search hit per page.

### Findery queries run (61)
1. static array passed by address decided from the argument type in codegen (usage)
2. is_static_array ABI shaping of T[N] by value parameter (similar)
3. where a parameter crosses as an address, ParamPassing ByAddress stamp (review)
4. tail call marking LLVM tail qualifier codegen decides (review)
5. null guard nested inside enum payload drop emit_refcount_dec_with_drop MaybeNull (similar)
6. ResultDrop from_abi SLOT_DROP discriminant decode runtime (symbol)
7. SLOT_DROP discriminant list runtime codegen sema duplicated (divergence)
8. dispatch exception clause class id compare chain rethrow tail (usage)
9. TagRoutes TagSwitch switch emission duplicate in lowerers (similar)
10. duplicates over exceptions and regions (duplicates)
11. dispatch by exhaustive HirType table deciding hash compare or sort key strategy (similar)
12. is_user_enum wraps_handle_class predicate used by codegen builtins (usage)
13. ReleaseShape enum payload teardown stamped by sema EnumTeardown (usage)
14. slot drop kind string shared owned array join state runtime release table (code)
15. lane width cap target advertises vector builtin codegen table (code)
16. SIMD level cap runtime dispatch compile-time table duplicate (divergence)
17. exception class id subclass closure table emitted by codegen and read by runtime (divergence)
18. runtime name list hand-kept with codegen no test ties both lists (review)
19. frame slot drop table emitted by codegen read by runtime FRAME_DROP stride offset (usage)
20. null test before release pointer nullable guard emitted in codegen and runtime (similar)
21. build cache key whole artefact fingerprint missing input (review)
22. TLS stream read write refusal close notify error mapping (code)
23. FFI marshal string array argument conversion ownership runtime (code)
24. future word coroutine result word encoding abi64 handle i64 (code)
25. dense map table indexed by id codegen scoped cache (code)
26. internal lint scope SEMA covers path rule table crates (code)
27. internal lint pass tests fixture must be rejected and accepted ratchet ceiling (test)
28. axle_mcp own introspection drop owned binding report (code)
29. lsp hover waiting future type rendering (code)
30. reactor io register socket readiness poll interest (code)
31. drop table exhaustive match on release kind writes FRAME_DROP descriptor (review)
32. widen value to i64 for the uniform handle ABI match on type (similar)
33. enum payload release clears moved slot to null when match arm starts (docs)
34. unwind failure exit release cleanup emitted per call site exception (usage)
35. abort by class name duplicated with abort by class id exception throw (similar)
36. FieldChain place walk folded by hand in codegen read place (similar)
37. codegen reads sema stamp instead of matching HIR kind for array element ownership (review)
38. is_value_type HirProgram is_bare_value_type twin predicate lowering (similar)
39. literal width adopt constant codegen cast width decision (code)
40. codegen match on enum variant to choose release of frame field kind (similar)
41. spawn thunk argument block unpack static array spill slot entry alloca (similar)
42. thread result release decision codegen handover transferred argument (review)
43. machine result drop coroutine frame result release stamped lowering (usage)
44. join collector Future all element release frame state (code)
45. synchronized lock release unwind path codegen emitted without stamp (review)
46. explicit drop statement nullable owner codegen release lowering (usage)
47. string free of owned string frame slot codegen decides owned string alloca (review)
48. slot class override codegen forces alloca combining two sema stamps (similar)
49. refcount atomicity decided by class in codegen Atomic Relaxed choice (code)
50. machine coroutine exception handler lowering frame unwind route (usage)
51. null pointer check removed by type when constructor memset zero field shared (docs)
52. Mutex fast path shard lock reentrant synchronized entries (code)
53. frame field kind decided per release in machine lowering and read back (similar)
54. exception poll after call site post call check emitted per callee (similar)
55. callable function value fat pointer code env calling convention codegen (similar)
56. discriminant list compared in two crates without a shared constant (divergence)
57. ABI constant table test asserts every discriminant decodes to a distinct variant (test)
58. frame teardown descriptor reader runtime test lays out entries as codegen writes (test)
59. payload binder moved slot cleared to null codegen match arm (similar)
60. codegen doc page says a rule the code does not hold (doc-sync)
61. memory tier page sema routing alloc tier stamp codegen reads kind (doc-sync)
