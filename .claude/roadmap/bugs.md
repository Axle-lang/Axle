# Bugs & corrections 🐛

> One of the seven thematic files of the ledger. The `§N.M` numbers are
> **stable identifiers**: they do not follow the order of the document and do not change
> when an entry moves to another file. The table that says in which file each id lives
> is in [`README.md`](README.md).

*Everything that crashes, corrupts memory or miscompiles — by decreasing severity.*

Entries are grouped by defect family; within each family, 🟡
come before 🟢. The `§N` numbers are stable and are never renumbered.
An entry stays open as long as the blocker described below is not lifted
; the one fixed in code is removed.

| id | Title | Severity | Area |
|---|---|---|---|
| `§280` | An abandoned task handle leaks on copy by assignment and in a partially drained `Future<T>[]` | 🟡 | sema · handle_flow |
| `§862` | An array field whose value enters a struct literal once no longer ever releases what a store moves | 🟡 | sema · drop_insertion (field plan) |
| `§841` | A value stored after the fact in a field that a struct literal carries sometimes stays unreleased | 🟢 | sema · drop_insertion |
| `§842` | The payload of an enum field of a struct is never released | 🟢 | sema · drop_insertion (field plan) × synth_destructors |
| `§843` | The environment of a closure passed directly as an argument is never released at `-O 0` | 🟢 | sema · escape × drop_insertion (closures) |
| `§580` | A native function that fills a buffer is held to `mut` only by its declaration | 🟢 | stdlib · native declarations |
| `§641` | A checked `throw` of a local bound from a call is reported twice | 🟢 | sema · hir_checks/ownership |
| `§524` | `mut` is accepted on a scalar or enum parameter, where it changes nothing | 🟢 | sema · hir_checks/ownership |
| `§526` | Reassigning a `mut` parameter does not have the same effect for a class and for a struct | 🟢 | sema · parameters |
| `§527` | A `for … of` variable or a `try` resource cannot be written | 🟢 | sema · loops / try |
| `§108` | A handle whose index comes out as `i64` keeps its register slot | 🟢 | sema · drop_insertion / stdlib net |
| `§1103` | A redirect's absolute Location is read after the response that owned it is released | 🟠 | stdlib · net, ownership |
| `§0.0` | `SlotDropKind::of_value` returns `None` for an array: result discarded without release | 🟢 | sema · launch_result / frame_drop |
| `§174` | Four `Thread` results remain leaked by choice (tuple, alias, trait slot, `async fn`) | 🟡 | sema · launch_result |
| `§340` | Two generic classes that are named after their parameter are refused | 🟢 | sema · instantiation |
| `§281` | A reserved word is reserved everywhere, without grammatical context | 🟢 | front-end · lexer |
| `§344` | The receiver leaks when the result is a projection of it | 🟢 | sema · drop_insertion |
| `§345` | Generic supertraits without type arguments; contract slot on a generic class left unbound | 🟢 | sema · traits |
| `§351` | An instance name is a string that the resolver must re-read | 🟢 | sema · generics |
| `§354` | A trait default from a dependency whose body names something other than `self`, its parameters and their members is refused | 🟡 | sema · traits |
| `§414` | TLS: all failures indistinguishable, negative timeout unspecified | 🟢 | tls |
| `§417` | `#[axle_native]`: no panic → exception safety net in front of the C ABI | 🟢 | stdlib · macros |
| `§433` | Generic instantiation loses the unwind snapshots: the frame's owned locals leak on the raising path of stdlib generics | 🟡 | sema + codegen · generics × unwind |
| `§435` | A thread prepared by `Thread::create` and never launched leaks its argument block | 🟢 | codegen + runtime · spawn |
| `§535` | A value stored behind a trait, or a conversion box to a trait, is not released | 🟡 | sema · drop_insertion × traits |
| `§536` | The exception path leaves an allocation unreleased | 🟡 | sema · drop_insertion × exceptions ; runtime · exception |
| `§537` | The HTTP client leaves buffers unreleased | 🟡 | stdlib · net ; sema · drop_insertion |
| `§538` | A task, a launch or its result value is not released | 🟡 | sema + codegen + runtime · concurrency |
| `§539` | A string or an element shared with a container is not released | 🟡 | sema · drop_insertion × collections |
| `§696` | A local moved into an `own` parameter on one branch is not released on the other path | 🟡 | sema · drop_insertion (release flags) |
| `§848` | A `catch` clause already covered by an earlier clause is accepted and never runs | 🟢 | sema · hir_checks/exceptions |
| `§849` | `use … as Alias` is ignored when the imported name is a type | 🟢 | sema · imports × type resolution |
| `§850` | A function bearing the name of an imported symbol produces a "compiler bug" message | 🟢 | sema · pre-passes |
| `§853` | A parameter of type `void` is accepted | 🟢 | sema · parameters |
| `§854` | A static field or an enum variant reached by `.` gives "Undefined variable" instead of E0027 | 🟢 | sema · field access |
| `§855` | E0004 carries two meanings: writing an immutable, reaching a member not visible | 🟢 | sema · diagnostic codes |
| `§860` | A diagnostic does not say which crate a same-named trait comes from | 🟢 | sema · type rendering |
| `§864` | A struct or a `pub(file)` method declared further down the file cannot be found | 🟢 | sema · declaration order |
| `§1016` | A field assigned from a local array that then leaves scope is left dangling, with no diagnostic | 🟠 | sema · ownership (field store) |
| `§1017` | `--target-cpu x86-64-v4`: a pivot search loop yields a garbage index | 🟠 | codegen · AVX-512 |
| `§1018` | Two files of one package that import each other cannot see each other's struct fields (E0016) | 🟡 | sema · module resolution |
| `§1072` | A `void` call is accepted as a call argument and as the arm of a value `match` | 🟠 | sema · assignability |
| `§1073` | A `catch` of a pointer-like non-class type is accepted silently | 🟡 | sema · hir_checks/exceptions |
| `§1019` | A module or directory named `f32` cannot appear in a `use` path | 🟢 | front-end · parser (same family as §281) |
| `§1020` | Two owned fields of a class cannot be swapped (E0765) | 🟢 | sema · ownership |
| `§1079` | isLoopback answers false for loopback spellings the connection resolves | 🟢 | stdlib · security review |
| `§1081` | A TLS close without close-notify is read as a normal end of an EOF-delimited HTTP body | 🟢 | stdlib · security review |
| `§1082` | The HTTP client has no default timeout, and a timeout bounds each read, not the exchange | 🟢 | stdlib · security review |
| `§1085` | A completed IO future that is cancelled never releases its result | 🟡 | concurrency · security review |
| `§1087` | The offload pool queue is unbounded and cancelling a future leaves its job queued | 🟢 | concurrency · security review |
| `§466` | A pool of reused cells leaks its moved cells: re-laying a grid grows without end | 🟡 | Leaks and memory releases |
| `§515` | A value type cannot be shared: `share a` on a struct is the intended door, and it is refused | — | Evidence and context |
| `§772` | An accessor that returns a field of its receiver leaks the receiver at `-O 0` | 🟢 | Evidence and context |
| `§775` | Four silent or unproven refusals in `drop_insertion`: leak or unproven read | 🟢 | Evidence and context |
| `§824` | Leaks probed by the re-read of `main..fix/ledger-sweep` | 🟡 | Evidence and context |
| `§829` | Suspicions from the second re-read of the branch, to probe | 🟡 | Evidence and context |
| `§915` | A `share` under a condition, or a `drop` nested in a `defer` of a reassigned name, leaks on the path that skips it | 🟡 | Open items consolidated from the audits |
| `§916` | An element passed to an `async fn` is judged by the sync argument rule, which ends at the call and not at the `await` | 🟡 | Open items consolidated from the audits |
| `§917` | A whole-field copy held in a local stays disqualified only if the holder's release is counted as a store of the field | 🟠 | Open items consolidated from the audits |
| `§918` | A copy inside a carried generic body may not be counted as a holder by the field plan | 🟢 | Open items consolidated from the audits |
| `§944` | A parameter array aliased by a non-`own` local: no evidence yet whether it is rejected | 🟡 | Open items consolidated from the audits |
| `§964` | `fuzz_sema` reproducer for a duplicate `HirNodeId` (I-SEMA-5) is not minted | 🟠 | Open items consolidated from the audits |
| `§981` | A `class` override is silently bypassed when the receiver is statically typed as the base | 🟡 | Open items consolidated from the audits |
| `§982` | A class store into a nullable field leaves the source readable, a store into a non-null field moves it | 🟡 | Open items consolidated from the audits |
| `§986` | A mutable global imported from a dependency is not refused as a constant | 🟡 | Open items consolidated from the audits |
| `§987` | A user function that wraps `panicMsg` is not known never to return | 🟡 | Open items consolidated from the audits |
| `§1011` | `preserves_caller_locals` keeps the codegen caches across a scalar-argument call without proving that no global reaches a caller local | 🟠 | Open items consolidated from the audits |
| `§1013` | The out-of-memory policy differs by tier | 🟡 | Open items consolidated from the audits |
| `§1030` | `handles::with` and `with_mut` are safe functions that dereference an arbitrary `i64` | 🟡 | Found while writing a maths library (2026-12-05, Axle 0.24.0) |
| `§1031` | The `HashMap` key is drawn from the same generator user code can read and reseed | 🟠 | Found while writing a maths library (2026-12-05, Axle 0.24.0) |
| `§1032` | `Pattern.matches` recompiles the pattern on every call and reads a compile error as `false`; `split` joins by newline | 🟡 | Found while writing a maths library (2026-12-05, Axle 0.24.0) |
| `§1046` | `padStart` / `padEnd` accept a pad target no ceiling refuses | 🟢 | Found while writing a maths library (2026-12-05, Axle 0.24.0) |
| `§1047` | A string above the payload bound is reported as out of memory | 🟢 | Found while writing a maths library (2026-12-05, Axle 0.24.0) |
| `§1048` | `Socket.read(0)` is read as one byte where the stream read refuses it | 🟢 | Found while writing a maths library (2026-12-05, Axle 0.24.0) |
| `§1049` | `System.getProperty` cannot tell an unset key from an empty value | 🟢 | Found while writing a maths library (2026-12-05, Axle 0.24.0) |
| `§1050` | Every `Random` instance is the one process-wide stream, and `seed` reseeds them all | 🟡 | Found while writing a maths library (2026-12-05, Axle 0.24.0) |
| `§1051` | `stringFromBytesRaw` hands an interior NUL to `AxleString::build`, whose contract says NUL-free | 🟢 | Found while writing a maths library (2026-12-05, Axle 0.24.0) |
| `§1055` | The runtime's panic containment does not run in the shipped archives | 🟠 | Found while writing a maths library (2026-12-05, Axle 0.24.0) |
| `§1056` | Runtime doors that hide a refusal or trust a pointer | 🟡 | Found while writing a maths library (2026-12-05, Axle 0.24.0) |
| `§1057` | The stats shims count before the allocation succeeds, and the profile hooks are unproven under the tracker | 🟡 | Found while writing a maths library (2026-12-05, Axle 0.24.0) |
| `§1058` | `axle_tls` and the reactor: deadlines and re-arms that do not do what the surface says | 🟡 | Found while writing a maths library (2026-12-05, Axle 0.24.0) |
| `§1059` | `std::io`: a NUL cuts a written line, a read error reads as end of input, a pipe has no size | 🟡 | Found while writing a maths library (2026-12-05, Axle 0.24.0) |
| `§1060` | `std::text`: quoting, JSON numbers, version, offsets and base64 strictness answer against their docs | 🟡 | Found while writing a maths library (2026-12-05, Axle 0.24.0) |
| `§1061` | `std::sys`: a long argument reads as empty, a long path reads as empty, `Process` loses its child | 🟡 | Found while writing a maths library (2026-12-05, Axle 0.24.0) |
| `§1062` | `std::time` and `std::net`: a recursion on `i64::MIN`, probes that multiply a deadline, closes that declare what they never raise | 🟡 | Found while writing a maths library (2026-12-05, Axle 0.24.0) |
| `§1063` | The stdlib build script checks less than it claims, and folds an enum discriminant with a wrapping shift | 🟡 | Found while writing a maths library (2026-12-05, Axle 0.24.0) |
| `§1153` | `@float(strict)` is lost when a small function is inlined into a caller of another mode | 🟡 | Requested by a server program |
| `§1165` | `1 << n` in an `i64` context shifts 32 bits: the constant form is right, the variable form is silently wrong | 🟠 | Requested by a server program |
| `§1166` | A generic class built inside a generic `Thread::run` entry fails LLVM verification | 🟠 | Requested by a server program |
| `§1167` | `ArrayList<Shared<Slot<K>>>` in a generic method, with a `spawn` on its elements, breaks codegen (`store_at`) | 🟡 | Requested by a server program |
| `§1168` | A class with a base class never frees the array a field assignment replaces | 🟠 | Requested by a server program |
| `§1169` | A generic class that implements a trait cannot be passed as that trait | 🟠 | Requested by a server program |
| `§1170` | A static call on a generic class does not parse as a statement | 🟡 | Requested by a server program |
| `§1172` | Ten shapes of plain code whose objects are never freed | 🟠 | Requested by a server program |
| `§1173` | A string literal holding `\0` stops codegen with an internal error | 🟡 | Requested by a server program |
| `§1174` | `new S()` on a struct zero-fills and ignores the field defaults | 🟠 | Requested by a server program |
| `§1175` | An `own` parameter is not dropped when a callee's error leaves the function | 🟠 | Requested by a server program |
| `§1176` | Overwriting an element of a `Shared<T>[]` does not release the old one | 🟠 | Requested by a server program |
| `§1177` | A function that assigns a field from its `own` parameter in two places stops the field freeing what it replaces | 🟠 | Requested by a server program |
| `§1180` | A string built from a field of a factory-made object leaks the object | 🟠 | Requested by a server program |
| `§1181` | Whether an array frees its class elements depends on how each value reached it | 🟠 | Requested by a server program |
| `§1182` | `getMessage()` leaks one block per catch below `-O3` | 🟡 | Requested by a server program |
| `§1183` | `ArrayList<Shared<T>>` as a field type is refused | 🟡 | Requested by a server program |
| `§1184` | A value-returning body that ends in a void call passes `check` and breaks codegen | 🟡 | Requested by a server program |
| `§1185` | `fmt` refuses `exception X extends Exception`, which `check` accepts | 🟡 | Requested by a server program |
| `§1189` | A runtime-built `string` is never freed in fourteen plain shapes | 🟠 | Requested by a server program |
| `§1190` | An atomic held by a class field is never freed | 🟠 | Requested by a server program |
| `§1192` | An `own` parameter returned on one path only is never freed on the other | 🟠 | Requested by a server program |
| `§1194` | An enum or a closure held by an abandoned task keeps what it owns | 🟢 | sema · frame teardown |
| `§1199` | A choice between two owners still leaks when it is returned, or held in an enum | 🟠 | sema · drop insertion |
| `§1210` | A named object is leaked when a cleanup raises over its `return` | 🟢 | `drop_insertion` |
| `§1201` | A field of type `B : Port` cannot be passed where a `Port` is expected | 🟠 | Requested by a server program |
| `§1202` | A generic class given as argument to a generic trait loses its own arguments | 🟠 | Requested by a server program |
| `§1203` | An owned local is never freed when the function returns through a ternary, or returns what a call made from it | 🔴 | Requested by a server program |
| `§1204` | A class field read into a local anywhere is never freed again when it is replaced | 🔴 | Requested by a server program |
| `§1212` | One checked nullable stored in an array, and no element is freed any more | 🔴 | Requested by a server program |
| `§1213` | `field?.method()` on a method that returns nothing stops the build with a codegen error | 🟠 | Requested by a server program |
| `§1214` | A method that takes a generic instance cannot be called from a method declared above it | 🟠 | Requested by a server program |
| `§1215` | `axle check --deep` fails with codegen errors on an `ArrayList` of a `std::concurrent` class, though the program builds | 🟠 | Requested by a server program |
| `§1216` | A class local lent to a call is never freed when the function returns the `enum` that call made | 🔴 | Requested by a server program |
| `§1217` | A class local assigned to a nullable local that the function returns is never freed | 🔴 | Requested by a server program |
| `§1219` | An array literal kept in a local and returned is released by nobody | 🟠 | `sema · drop_insertion` |
| `§1220` | An `https://` exchange blocks the carrier that runs its task | 🟠 | `stdlib · axle_tls` |
| `§1221` | A `Shared` made by a getter and passed straight to a method that stores it is never released | 🔴 | Requested by a server program |
| `§1222` | An object made by a method call and passed straight as an argument, in a constructor, is never freed | 🔴 | Requested by a server program |
| `§1223` | A local array of `enum` values is never freed when the function returns one of its elements | 🔴 | Requested by a server program |
| `§1224` | A `Shared` local lent to a call whose struct result is returned at once is never released | 🔴 | Requested by a server program |
| `§1226` | The leaks the ownership journeys pin, reduced | 🟠 | `sema · drop_insertion` |
| `§1227` | A second name of an object given away still reads it | 🔴 | `sema · ownership flow` |
| `§1228` | A store between owners in a loop header stops the build | 🟠 | `sema · drop_insertion × loops` |
| `§1229` | What a loop that mixes two owners still leaks | 🟠 | `sema · drop_insertion × loops` |
| `§1230` | Four ownership leaks met while fixing others | 🟠 | `sema · drop_insertion` |
| `§1231` | A nullable function cannot be called after its null check | 🟢 | `sema · calls × narrowing` |
| `§1233` | A `match` whose arms return, in a function that answers `T \| null`, fails LLVM verification | 🟡 | Requested by a server program |

## Leaks and memory releases

### §696 — A local moved into an `own` parameter on one branch is not released on the other path 🟡

```axle
fn eat(own n : Node) : void {}
let b : Node = bind(a);          // initializer: a name, or a call that may return an alias
if (log.n == 7) { eat(b); }      // moved on one path only
                                 // skipped path: b is released by nobody
```

**Repro**: `-O 0 --alloc-stats` on the path where `eat` is not called → one more allocation
than releases. The release flag (`bindings/drop_flags`) serves the `let` of a bare allocation
(`new T(..)`, `new T[n]`) or of a call whose callee returns its result as unique ownership
(`CalleeReturns::hands_over`), in an `async fn` as elsewhere, and a `drop` in a branch,
whether or not a store follows it. A call whose result is one of its arguments (`HirFunction::result_alias` is
`Input`, `return self`) joins that argument's support to the declaration, as in `let b = a;`, and
the flag serves it; assigned by a store (`b = a.me()`), it joins both sets as
`b = a;` does (`CalleeReturns::local_that_is`). Remain retained by name: a local initialised by a call that can return
one of several arguments (`AnyInput`) or assigned from such a call (all arguments are
retained, `bindings::result_names`), or by another name, a name assigned from another outside the proven case (a store on the
spine of the declaring block, a target stored once and never moved before, a source
never stored), a member of an alias set stored under a branch or in a loop
that an exit value names, that a copy after the store names, that leaves through a `drop` or
into a value returned as non-primitive or thrown, or whose slots own storage.
A store, an instruction of the owner's block, into a member of an alias set splits the value
(`bindings::split_store`): each half keeps its flag, and the following stores of the
same block are ordinary stores under the flag of the new half. A member stored
under a branch or in a loop separates from the value
(`Walker::part_from_the_value`): the shared value is released by a hidden name that does not leave it,
the member's own values by a flag of its own, and its departure marks the flag of the
value it holds (`Walker::value_selected_mark`). A name moved by the very instruction that
assigns to it (`b = grow(b)`) is served when the stored value is a storage that this body
alone owns.

The flag serves every exit door of the table `bindings::departure_doors` (guarded argument,
constructor argument, store into a field, a slot or through a pointer, enum payload, `share`),
the `refill` loop included; only a launch and a deferred body, a closure or an `async`
block remain outside the flag.

**Cause**: a name passed to `own` is withheld by name before the walk (`Withheld::MovedOut`) when
no flag serves it; nothing then tells the exit which path moved the value.

**Lead**: the model is "a name, or a set of alias names, owns a value; each path moves it or not; the
exit release is guarded by a flag whose state is exactly 'still owned'". Each retained form rests on a clause of
`flag_candidates` / `DropFlags::planned`, which is what must be lifted:

| Retained form | Clause that retains it | What lifting it requires |
|---|---|---|
| call result that may return one of several arguments, declared or stored by an assignment | `ResultAlias::AnyInput` | a record per path of the argument the result was; stays retained (leak, never a double release) |
| member of an alias set stored under a branch or in a loop, that an exit value names, copied after the store, or that leaves into a value returned as non-primitive or thrown | `Scan::parts_from_the_value` (`kept_by_no_exit`, `copied_before`, `read_after_the_releases`) | an exit that names the member or a later copy holds one of two values, and a later store changes the selector under the copy (`s2c`); a mark in a value that `Walker::handle_return` evaluates after the exit's releases would run after the release it decides: the value-chosen mark would have to be set before the exit chain (`walk/return_exit.rs`). Stays retained (leak, never a double release) |
| alias set of an array whose slots own storage, stored and from which a name leaves | `Scan::a_store_parts_the_names` (`slot_owning`) | the snapshot that receives the release of the shared value is not the proven owner of the slots: it would free the buffer without them; the element proof (`sole_object_owners`) is by name on the intact body, a proof by value would be needed |

The member named by an exit value (`s2b`, `return a;`) would be lifted by the same value-chosen mark,
set before the exit's releases: `Walker::handle_return` emits the chain before a value left in the
terminator, and the exit retention spares a name by `LocalId`, never the `held` snapshot.
The copy after the store (`parted.rs`, `s2c`) stays retained: the copy names one of two values and a
later store changes the selector under it. `AnyInput` first requires an element `OneOf{indices}` of the
kernel lattice (whole inputs at each path): "a part of an input" is not testable at run time.
**Guard**: `tests/samples/compile_pass/memory/conditional_own_move_releases_on_the_other_path.axle`,
`.../conditional_own_move_of_a_call_result_releases_on_the_other_path.axle`,
`.../call_result_stored_into_a_name_releases_on_the_other_path.axle`,
`.../drop_in_a_branch_releases_on_the_other_path.axle`,
`.../async_binding_moved_on_one_path_releases_on_the_other.axle`,
`.../alias_set_with_a_store_releases_both_values.axle`,
`.../drop_in_alias_set_releases_on_the_other_path.axle`,
`.../dropped_value_then_stored_releases_each_value.axle`,
`.../alias_set_stored_on_some_paths_releases_each_value.axle`,
`.../async_alias_set_stores_release_each_value.axle`,
`.../call_result_naming_its_receiver_releases_once.axle`,
`.../local_parked_in_an_object_on_some_paths_releases_on_the_others.axle`,
`.../shared_on_some_paths_releases_on_the_others.axle`,
`.../own_parameter_moved_on_one_path_releases_on_the_other.axle`,
`.../alias_set_member_stored_on_some_paths_then_moved_releases_each_value.axle`, the cases
`test_call_result_*` of `drop_aliases_and_deferred.rs`, and the cases
`test_own_move_in_a_*` / `test_own_move_of_a_call_result_*` / `test_own_move_of_*alias*` /
`test_own_move_through_a_constructor_*` / `test_share_on_one_path_*` of
`drop_releases.rs` and `test_drop_flag_*` of `drop_flags.rs` hold the served forms; one case
per retained form is added to the extension.

**Severity**: 🟡 (leak, never a wrong release).

### §535 — A value stored behind a trait, or a conversion box to a trait, is not released 🟡

An object lent to a parameter typed by trait is returned to its owner, and a call
through the trait follows its declarers. Remain the values **stored** behind a
trait: an element of an array of traits, a field typed by trait, an object launched into a task under its
trait type, and the box that carries the `__type_id` of a primitive, a struct or an
enum converted when it survives the call that created it. Nothing releases them
at scope exit.

**Repro**: the 7 samples of `tests/samples/compile_pass/` that carry
`// ALLOC_UNBALANCED: a value held behind a trait is not released`:
`concurrency/thread_trait_dispatch_polymorphic_workers.axle`,
`generics/trait_typed_array_param.axle`,
`memory/param_parked_through_a_trait_slot.axle`,
`oop/primitive_to_trait_value_escaping.axle`,
`oop/trait_application_in_array_and_extends.axle`, `oop/trait_is_narrowing.axle`,
`stdlib/io/stdlib_object_dispatches_in_user_code.axle`.
Each is measured by `axle build -O 2 --alloc-stats`, then by running the binary.

**Where**: `crates/2-sema/axle_sema_passes/src/hir_passes/memory/drop_insertion/` (the elements
of an array of traits and a trait-typed field have no release deposited); the box
of a value type comes from `hir_builder/expr/dispatch/calls/traits/trait_box/`; the trait-typed field is also §83.

**Guard**: the sweep `every_run_sample_releases_what_it_allocates_or_says_why_not`
(`crates/6-tools/axle_cli/tests/integration/alloc_balanced.rs`). A corrected sample
that keeps its mark fails the sweep: the fix removes the marks and
lowers `UNBALANCED_CEILING` by as many.

**Severity**: 🟡 (leak on a correct path, never a wrong release).

### §536 — The exception path leaves an allocation unreleased 🟡

An exception message that is read, relayed or rebuilt (`e.message` in another `throw`, a view of the
message bound to a local, read in a lambda), or an exception thrown by a stdlib function with a
borrowed message, leaves a buffer or the exception object unreleased. The samples that
throw in a loop leak one allocation per turn.

**Repro**: the 7 samples of `tests/samples/compile_pass/` that carry
`// ALLOC_UNBALANCED: an exception path leaves an allocation unreleased`, for example
`concurrency/async_catch_reads_exception_field.axle`, `concurrency/async_throw_with_a_borrowed_message_then_cancel.axle`, `concurrency/await_all_throws_first.axle`, `concurrency/thread_entry_throws_a_borrowed_message.axle`, `exceptions/catch_rethrows_its_message_in_another_exception.axle`, `exceptions/caught_exception_message_reads_field_zero.axle`.
Each is measured by `axle build -O 2 --alloc-stats`, then by running the binary.

**Where**: `crates/2-sema/axle_sema_passes/src/hir_passes/memory/exception_message.rs` ; `crates/4-runtime/axle_runtime/src/exception/` (`free.rs`, `native_throw`) ; `crates/3-codegen/axle_codegen_lowering/src/exceptions/caught_object.rs`.

**Guard**: the sweep `every_run_sample_releases_what_it_allocates_or_says_why_not`
(`crates/6-tools/axle_cli/tests/integration/alloc_balanced.rs`). A corrected sample
that keeps its mark fails the sweep: the fix removes the marks and
lowers `UNBALANCED_CEILING` by as many.

**Severity**: 🟡 (leak on a correct path, never a wrong release).

### §537 — The HTTP client leaves buffers unreleased 🟡

Each exchange of the HTTP client (request built, response read, body split, redirection, delay) leaves
a dozen buffers or more unreleased. The leak is in the Axle code of the stdlib and in what the
compiler emits for it, not in the sample.

**Repro**: the 16 samples of `tests/samples/compile_pass/` that carry
`// ALLOC_UNBALANCED: the http client leaves buffers unreleased`, for example
`net/http_loopback_binary_body.axle`, `net/http_loopback_bodyless_responses.axle`, `net/http_loopback_chunked.axle`, `net/http_loopback_chunked_trailer.axle`, `net/http_loopback_conflicting_length.axle`, `net/http_loopback_content_length.axle`.
Each is measured by `axle build -O 2 --alloc-stats`, then by running the binary.

**Where**: `crates/5-stdlib/axle_stdlib/axle/` (`net` modules of the HTTP client); the families of this file that touch strings stored in a container and the exception path probably contribute there.

**Guard**: the sweep `every_run_sample_releases_what_it_allocates_or_says_why_not`
(`crates/6-tools/axle_cli/tests/integration/alloc_balanced.rs`). A corrected sample
that keeps its mark fails the sweep: the fix removes the marks and
lowers `UNBALANCED_CEILING` by as many.

**Severity**: 🟡 (leak on a correct path, never a wrong release).

### §538 — A task, a launch or its result value is not released 🟡

An object argument handed to a launch, a task result abandoned, cancelled or awaited through `Async::all`, a `Future` stored then abandoned on a path: one of them stays allocated. Several samples carry a name asserting the opposite (`…_is_released_once`) and yet count one more allocation than releases, which requires first checking whether the counter sees the release done in the runtime.

**Repro**: the 6 samples of `tests/samples/compile_pass/` that carry
`// ALLOC_UNBALANCED: a task, a launch or what it resolves to is not released`, for example
`concurrency/await_all_stored_future.axle`, `concurrency/await_all_timeout_cancel.axle`, `concurrency/task_crew_spreads.axle`, `concurrency/spawn_ctor_parks_self_then_raises_keeps_the_object.axle` (a `spawn new` whose constructor parks `self` then raises: its twin without `spawn`, `exceptions/heap_object_whose_constructor_parks_self_then_raises.axle`, releases everything).
Each is measured by `axle build -O 2 --alloc-stats`, then by running the binary.

**Where**: `crates/2-sema/axle_sema_passes/src/hir_analyses/memory/launch_result.rs`, `hir_passes/memory/escape/handover/`, `hir_passes/concurrency/machine_lowering/` ; `crates/4-runtime/axle_runtime/src/concurrency/result_drop.rs` ; the counter: `crates/3-codegen/axle_codegen/src/compiler/alloc_stats.rs` (`ALLOC_STATS_REDIRECTS`).

**Guard**: the sweep `every_run_sample_releases_what_it_allocates_or_says_why_not`
(`crates/6-tools/axle_cli/tests/integration/alloc_balanced.rs`). A corrected sample
that keeps its mark fails the sweep: the fix removes the marks and
lowers `UNBALANCED_CEILING` by as many.

**Severity**: 🟡 (leak on a correct path, never a wrong release).

### §539 — A string or an element shared with a container is not released 🟡

A key string or element copied into a `HashMap`, a `HashSet` or an `ArrayList`, an element read then kept while a call moves it, a re-aliased array of arrays: one of the copies stays unreleased.

**Repro**: the 11 samples of `tests/samples/compile_pass/` that carry
`// ALLOC_UNBALANCED: a string or an element shared with a container is not released`, for example
`memory/element_read_kept_across_a_displacing_call.axle`, `memory/element_read_kept_across_a_loop_that_displaces.axle`, `memory/element_read_kept_for_a_deferred_read.axle`, `memory/owned_class_element_aliased_between_buffers.axle`, `memory/shared_array_element_balanced.axle`.
Each is measured by `axle build -O 2 --alloc-stats`, then by running the binary.

**Where**: `crates/2-sema/axle_sema_passes/src/hir_passes/memory/string_acquire/`, `hir_passes/memory/drop_insertion/elements/` ; the carried bodies of the collections in `crates/5-stdlib/axle_stdlib/axle/`.

**Guard**: the sweep `every_run_sample_releases_what_it_allocates_or_says_why_not`
(`crates/6-tools/axle_cli/tests/integration/alloc_balanced.rs`). A corrected sample
that keeps its mark fails the sweep: the fix removes the marks and
lowers `UNBALANCED_CEILING` by as many.

**Severity**: 🟡 (leak on a correct path, never a wrong release).

### §524 — `mut` is accepted on a scalar or enum parameter, where it changes nothing

```axle
fn inc(mut v : i32) : void { v = v + 1; }
var k = 1;
inc(k);              // k is still 1: the value is a word, copied
```

Passing by value is intended. What lies is the signature: `mut` promises a write in
the caller that nothing does, and the doc said so until now for a scalar.

**What blocks**: nothing; refuse the `mut` prefix on a parameter whose type is a scalar
or an enum with no fields, in `hir_checks/ownership/mutate.rs`, with an error code from the catalogue.
A parameter remains reassignable in its body without `mut` (`lower_param`).

**Guard**: a `compile_fail`; the CHANGELOG says so under Breaking.

**Severity**: 🟢 (a misleading promise, no miscompilation).

### §580 — A native function that fills a buffer is held to `mut` only by its declaration 🟢

An `extern "C"` declaration has no body: nothing checks that a buffer it fills
is declared `mut`. The same blind spot for a write through the raw address of a buffer
(`addrAsPtr(bufferAddr(buf) + offset)` passed to a native): the two `readBytes` of
`crates/5-stdlib/axle_stdlib/axle/net/net.axle` fill `buf` this way and declare it without
`mut`, because E0281 sees no write there.

**What blocks**: a review of the stdlib's native declarations that write an
argument, and a decision on the raw address: count it as a write for E0281.

**The same with a byte intrinsic** (requested by a server program, axle 0.25.0, 2026-12-23): `setU32BE` is not counted as a
write either. `fn store(out : u8[]) : void { setU32BE(out, 0, 0x01020304); }` compiles and changes the caller's
array, even one bound with `let`; with `mut out`, which says the truth, it is refused by E0281. Same at `-O 0` and
`-O 2`. Here nothing is raw: the compiler knows the intrinsic, so it can count it as a write.

**Guard**: a test that lists the stdlib natives taking an array without `mut` and checks them against
a hand-kept list.

**Severity**: 🟢.

### §641 — A checked `throw` of a local bound from a call is reported twice 🟢

```axle
let t : Boom = mkBoom();
throw t;        // the call is blamed, then the `throw` of `t`
```

The second transfer of a binding, the `drop` in a loop and the checked `throw` of a constructor at an
uncaught `new` each report once (their unit tests assert the single code). What stays open is the
`throw` of a local bound from a call: the call is blamed, then the `throw` of `t`, which
`callee_already_charges` does not recognise as the same call. The user reads two errors for one fault.

> **To reconfirm:** the repro was not run on the current tree.

**What blocks**: deciding which site carries the diagnostic and de-duplicating at emission rather
than by a case per code.

**Guard**: a `hir_checks/exceptions/exception_check.rs` test over this shape asserting one `E0005`.

**Severity**: 🟢 (duplicated message, no program wrongly compiled).

### §526 — Reassigning a `mut` parameter does not have the same effect for a class and for a struct

```axle
fn rebind(mut c : C) : void { c = new C(); }     // class: only the local name changes
fn reset(mut p : P) : void { p = P { x : 0 }; }  // struct: writes to the caller
```

A `mut` parameter of a class is a pointer passed by value: reassigning the name does not touch
the caller. For a struct, the name is the address of the caller's storage and `p = …` writes it.
Two meanings of one same `mut` on a reassignment.

**What blocks**: a decision: refuse `c = …` on a `mut` parameter of a class, or
document it as the difference between an object and a value.

**Guard**: a `compile_fail` if refused, otherwise a sentence in `keywords.md` and a sample that
freezes the behaviour.

**Severity**: 🟢.

### §527 — A `for … of` variable or a `try` resource cannot be written

```axle
for q of points { q.x = 5; }   // E0004, and no `var` to write to on q
```

The loop variable is immutable because a write into the phi node would be lost
(`hir_builder/stmt/loops.rs`); the reason holds only for a struct element. For a class
element, `q.x = 5` would write the object, and only `q.bump()` (`mut self`) passes. A `try` resource
is an immutable `let` in the same way.

**What blocks**: a syntax decision (a `mut` marker on the loop variable) or
a rule (forbid only the struct element).

**Guard**: a `compile_pass` that writes a field of a class element.

**Severity**: 🟢.

### §280 — An abandoned task handle leaks on copy by assignment and in a partially drained `Future<T>[]` 🟡

The release of an abandoned task handle reads `Unread::EveryPath`, the dual of
the E0769 set, joined by **intersection**: a refusal may rest on a path
that abandons a borrow, a release does not, since it is emitted at *every* scope exit.

A handle also lives in an element of `Future<T>[]`. An array drained in part
(`await fs[0]`, `fs[1]` never read) leaks the abandoned element: the release is
registered per scalar local, and the walk cannot name an element of the buffer.

The declared copy form (`let h = g;`) is fixed: a copy transfers the same
handle to a second name, the reservation follows the owner of the handle, and a read
by any name settles the alias set — a cancel is due exactly when
no name reads it on any path. The target of a declared copy dies at the latest
with its source, so a cancel at the source's exit finds no surviving name.
Overlap by assignment (`h = g;`) remains a leak: the lifetimes of the two
names are not ordered there, and the reservation is abandoned rather than emitting a
cancel under a surviving name.

**Where**: `crates/2-sema/axle_sema_passes/src/hir_analyses/shared/handle_flow/flow.rs`
(`Flow::rebind`, `Flow::settle`, `Flow::revive_release`),
`crates/2-sema/axle_sema_passes/src/hir_analyses/shared/handle_flow/walk/alias.rs`,
`crates/2-sema/axle_sema_passes/src/hir_analyses/shared/handle_flow/walk.rs`,
`crates/2-sema/axle_sema_passes/src/hir_passes/memory/drop_insertion/handles/abandoned.rs`
(`abandoned_future_handles`).

**Docs**: `docs/internal/concurrency/handle-space.md` ("An abandoned task reads as
consumed"), `docs/internal/sema/transforms/drop-insertion.md` ("Off-ledger
releases").

**Repro**: `let fs : Future<i32>[] = [ spawn work(), spawn work() ]; let v = await fs[0];`
then no read of `fs[1]`: the HIR emits no `cancel_future_handle` for
the abandoned element.

**What blocks**: the release registry is indexed by `LocalId` and
`emit_dec` builds the operand from that local. Naming an element requires an entry
per element (local + constant index) and one instruction per element, hence a
change to `crates/2-sema/axle_sema_passes/src/hir_passes/memory/drop_insertion/walk/decl.rs`
and `crates/2-sema/axle_sema_passes/src/hir_passes/memory/drop_insertion/walk/emit_dec.rs`.

**Guard**: `crates/2-sema/axle_sema_passes/src/hir_passes/memory/drop_insertion/handles/abandoned.rs` —
`test_abandoned_handle_copy_with_neither_name_read_is_cancelled_once` (copy form,
fixed), `test_abandoned_handle_copy_read_through_one_name_is_not_cancelled`
(anti-double-release control),
`test_abandoned_handle_partly_drained_array_element_is_not_cancelled` (pins the
remaining form, to be turned into a per-element cancel).

**Severity**: 🟡 leak (never a wrong release).

**Depends on**: no open entry; linked to the E0769 refusal (`docs/internal/errors/codes/concurrency.md`).

### §108 — A handle whose index comes out as `i64` keeps its register slot 🟢

```axle
fn ask(sock : Socket, path : string) : Wire ! IOException {
    let inp : SocketInputStream = sock.getInputStream();
    return new Wire(inp.rawHandle(), false);   // the index survives `inp`
}
```

**Where** : `crates/0-base/axle_hir_core/src/naming/handles.rs` (`HANDLE_RAW_INDEX_METHOD`) ;
`crates/2-sema/axle_sema_facts/src/ownership/locals/released_elsewhere.rs` (`ReleasedElsewhere::index_escaped`, l. 64 and 195)
(`ReleasedElsewhere::index_escaped`) ;
`crates/2-sema/axle_sema_passes/src/hir_passes/memory/drop_insertion/ledger/release.rs`
(`Withheld::HandleIndexEscaped`).

**Docs** : `docs/internal/memory/runtime/destructors.md` ; `docs/internal/memory/tiers/overview.md`
(the register slot of a stream) ; `HandleIndexEscaped` is described in
`docs/internal/sema/transforms/drop-insertion.md` (« Withholdings », point 4).

**Repro** : the block above. `rawHandle()` returns the register index as an `i64`,
and nothing in the HIR follows a number: the `Wire` reads it after `ask` has returned.
`drop_insertion` therefore withholds the release of `inp` (`Withheld::HandleIndexEscaped`).
Releasing it at that point would rebuild the same `Box` twice if the index were
recycled (SIGSEGV, measured on `net/http_loopback_pipelined_two_messages.axle`).

**What blocks** : the price is one register slot per stream, never released. The
`Wire` carries only a number, so the pass has no name to follow. The fix is for the
`Wire` to carry the ownership: either a `Wire` that takes the stream itself (`own
SocketInputStream`) and becomes the name that is followed, or a typed `i64` whose
construction is a transfer that `moved_out` recognises.

The first path costs more than it seems. `Wire` is public (TLS uses it too), and its
callers (`new Wire(inp.rawHandle(), false)`, four network samples) would have to
migrate. Nothing makes the destructor of an object release its handle-class field
either: teardown is registered only for a local.

**Guard** : `crates/6-tools/axle_cli/tests/integration/handle_release_hir.rs::test_a_handle_whose_index_is_read_out_is_released_by_nobody`
pins that `ask`, which binds two streams, releases only the output one: the index of
the input stream leaves in the `Wire`. The test counts one release in `ask`: two would
be the defect (the slot returned under the reader), zero the over-correction. It must
stay true after the fix, which is that the teardown of the `Wire` releases the input
stream, pinned on the `Wire` and not as a count in `ask`.

**Severity** : 🟢 (one register slot per stream, bounded leak, never a double release).

**Depends on** : none.

### §0.0 — `SlotDropKind::of_value` returns `None` for an array: a discarded result leaks 🟢

A `T[]` returned by a task whose result nobody consumes, a discarded `Future<T[]>` and
the element of a `join` go through `SlotDropKind::of_value`, which returns `None` for
an array. A `SpawnResult::Discarded` `T[]` is released by the thunk (`result_release`);
the forms this path does not cover remain open: the task's `unclaimed_release`, a
discarded `Future<T[]>` and an element of `join`.

**Where** : `crates/0-base/axle_hir_core/src/verdict/memory/release/frame_drop.rs` (`SlotDropKind`,
`of_value`, `abi_discriminant`) ; `crates/4-runtime/axle_runtime/src/concurrency/coro/types.rs`
(`ResultDrop`, which carries neither `Array` nor the per-element walk) ;
`crates/4-runtime/axle_runtime/src/concurrency/task/tcb.rs` (`ResultRelease`).

**Docs** : `docs/internal/concurrency/event-loop.md` (« A frame's owned fields are
released on every teardown path, cancel included ») ; `docs/internal/codegen/lowering/concurrency.md`
(« The teardown descriptor »).

**Repro** : a `Future<i32[]>` coming from an `async fn` that returns a `T[]` (`new T[n]`),
never awaited: `of_value` names no release for its result.

**What blocks** : the ABI discriminant `SLOT_DROP_ARRAY` exists (one thunk per element
type, used by frame fields), but `ResultDrop::from_abi` does not decode it, and there is
no release on the result side: `ResultDrop` knows only `String`, `Shared` and `Owned`.
The per-array release must be carried there, which means a serialised variant of
`SlotDropKind` (CONV-005), a bump of `CURRENT_SCHEMA_VERSION` and a rebuild of the four
staticlibs. It is an ABI change: it waits for a go.

**Guard** : `--alloc-stats` cannot be the oracle: the redirection rewrites only the user
module, so after the fix the release is made by the runtime, uncounted, and the counter
would report a leak even when repaired. What stays observable in the corpus is the half
"no double release, correct value"; the leak is measured as RSS on a gradient of
discarded results, outside the process.

**Severity** : 🟢 (leak, never a wrong release).

**Depends on** : no open entry; the ABI change is to be decided, and it touches
`CURRENT_SCHEMA_VERSION` (see `reference.md`, tripwires §14).

### §466 — A pool of reused cells leaks its moved cells: re-laying a grid grows without end 🟡

The `DataGrid` of a widget library reuses the cells from one pass to the next: `kept` returns the index
of an unchanged cell (and retires its slot by writing `ids[j] = -1`), then `build` copies
`spare[n] = w` and `cells[i] = spare[i]`. The object that `cells[i]` overwrote is released
by no one: the element-reclaim proof refuses both stores, because `w` comes from `fetch`,
which can return `self.cells[j]` — a `returned_storage` that is exactly `Unproven` — and
because the copy loop reads one candidate array through another.

Measured on a long-running monitor: RSS goes from 30 MB to 92 MB in 60 s (~1.2 MB/s), unchanged after
the fix that releases `Rebuilt.kid` (the producer behind trait dispatch).

**Where** : `crates/2-sema/axle_sema_passes/src/hir_passes/memory/drop_insertion/elements/reclaim_proof.rs`,
`elements/element_reclaim.rs`, and the grid widget of the application.

**Repro** : `cargo build`, then run the monitor for a minute and sample
`/proc/<pid>/status` (`VmRSS`); the HIR of `DataGrid.build` carries no `reclaim_slot`
on `self.field#19`/`#22` (the two cell arrays), and an `LD_PRELOAD` interposer of
`malloc`/`free` attributes the lost blocks to the `new Widget[N]` arrays of the pool
(it aborts under preloading — so the attribution rests on the HIR, not on the measurement).

**What blocks** : the reuse protocol (« `kept` retires the slot it returns ») is a fact
about `ids[j] = -1` that no analysis carries. It needs either a move fact at element
granularity (the retired slot stops being a name), or a handover annotation on the
`kept`/`build` pair — the current proof is per place and per body, and cannot see that a
slot read in a loop has been returned.

**Guard** : a sample of the exact shape (`ALLOC_BALANCED`), plus the RSS measurement on
the monitor outside the corpus.

**Severity** : 🟡 (leak on a correct path; the program does not double-release).

## Concurrency and runtime

### §174 — Four `Thread` results are leaked on purpose (tuple, alias, trait slot, `async fn`) 🟡

The `string` result of a `Thread` entry is now released by the worker:
`returns_owned_string` recognises an `own : string` parameter returned as it is, so the
entry that hands back to the caller the buffer it was given is proven, and the thunk
releases it through `SlotDropKind::String`. The other named forms were already covered:
`T[]`, a struct with a destructor, a handle class and an owned object returned through an
`own` parameter (`HirSpawn::result_release`).

Four forms stay leaked **on purpose**, because a wrong release would be a double free
(`handles::release` rebuilds a `Box`):

- a tuple with owned fields (no arm of `release_of`; `SlotDropKind::of_value` returns `None`);
- an alias return `return p;` from an entry whose ownership nothing proves (provenance `Unproven`);
- an entry through a trait slot or a function value (no single resolved owner, E0748);
- an `async fn` entry (`CoroCreate`, which `launched_hands_over` refuses).

**Where** : `crates/2-sema/axle_sema_passes/src/hir_analyses/memory/launch_result/proofs.rs`
(`CalleeVerdicts`, `call_hands_over`) ;
`crates/2-sema/axle_sema_passes/src/hir_analyses/memory/thread_result_release.rs` ;
`crates/2-sema/axle_sema_passes/src/hir_passes/memory/escape/handover/fate.rs`
(`thread_result_walk`).

**Docs** : `docs/internal/concurrency/thread-world.md` (the result of a `Thread` entry) ;
`docs/internal/sema/analyses/lowering-stamps.md` (`HirSpawn::result_release`).

**Repro** : a `Thread` entry that returns a tuple with owned fields, an alias `return p;`,
an entry reached through a trait slot, or an `async fn`: nobody releases the result.

**What blocks** : each form needs the missing provenance fact — the arm of `release_of`
for the tuple, a single-ownership proof for the alias and the trait slot, and the handover
proof for a `CoroCreate` — and each one leans to the anti-conservative side if it is
wrong: it releases storage the caller still holds.

**Guard** : no `ALLOC_BALANCED` marker, because the handle's slot is minted and returned
in the staticlib that the counter does not see. Existing tests:
`crates/2-sema/axle_sema_passes/src/hir_passes/memory/escape/handover/tests.rs::test_handover_thread_handle_result_is_walked_by_the_worker`
and
`crates/6-tools/axle_cli/tests/integration/launch_result_ir.rs::test_a_thread_handle_result_is_released_by_its_worker`.
The `string` result is held by
`launch_result_ir.rs::test_a_thread_string_result_is_freed_by_its_worker`, under the two
samples `thread_result_string_is_released.axle` and
`thread_entry_forwarding_its_own_string_is_released_by_the_worker.axle`.

**Accepted residual** : the release call is emitted without a post-call exception poll,
as in `dtor::emit`, because the `__release` shim is documented as never raising.

**Severity** : 🟡 (leak, never a wrong release).

**Depends on** : `§165` (task handle = bare `i64`).

## Sema, checks and diagnostics

### §340 — Two generic classes that name each other on their parameter are refused 🟢

When `List<T>` names `ListIterator<T>` and `ListIterator<T>` names `List<T>`, the class
declared first reads the other as a reservation: sema refuses with E0001
(`class … is not generic`). The refusal is clean, with no invalid module.

**What this prevents** : a Java-style `list.iterator()`, which returns an `Iterator<T>`
object (`ArrayListIterator<T>` named from `ArrayList<T>`). The collections' iteration
protocol goes through an integer cursor (`nextSlot` / `elementAt`) because of this.

**Where** : `crates/2-sema/axle_sema_lowering/src/hir_builder/stdlib_class/` (`synthesize.rs`, `instantiate/`).

**Docs** : `docs/internal/sema/typing/traits-and-generics/generics.md` (« Limits / Uncabled »).

**Repro** :

```axle
class List<T> {
    items : T[];

    List(items : T[]) {
        self.items = items;
    }

    pub fn iterator(self) : ListIterator<T> {
        return new ListIterator<T>(self);
    }
}

class ListIterator<T> {
    list : List<T>;

    ListIterator(list : List<T>) {
        self.list = list;
    }
}

fn main() : i32 {
    return 0;
}
```

**What blocks** : the abstract instance of each class can only be completed once both
classes are lowered, whereas sema cuts it from members that are not yet lowered.

**Guard** : `tests/samples/compile_fail/generics/mutual_generic_cycle.axle` (the repro
above, expecting E0001, the diagnostic that `generics.md` gives for this refusal); after
the fix it becomes a `compile_pass` with exit 0, followed by `ArrayList.iterator()` in the
stdlib.

**Severity** : 🟢 (surface refused with a diagnostic, no corruption).

**Depends on** : blocks the `iterator()` form of collection iteration.

### §281 — A reserved word is reserved everywhere, with no grammatical context 🟢

**Where** : `crates/1-frontend/axle_lexer/src/keywords.rs` (`KEYWORDS`) ;
`crates/1-frontend/axle_lexer/src/token.rs` (the `#[token(…)]` variants) ;
`crates/1-frontend/axle_parser/src/parser/tests.rs`
(`test_expect_identifier_accepts_contextual_keywords_with_lexer_spelling`, which shows
that a few words are already accepted as identifiers at specific places).

**Docs** : `docs/internal/language.md` (the surface) ; `docs/public/` (the pages that name the
words).

**Repro** : `of`, `type`, `drop` are refused as identifiers by the lexer
(`KEYWORDS`: each word is its own token, never `Identifier`), although the grammar does
not claim each one at every one of these places. `let of : i32 = 1;` is refused at parse
(« expected an identifier, found `of` »).

**What blocks** : each removal from `KEYWORDS` must be justified production by production
in the grammar: no removal is safe without that re-reading. It is a visible syntax change
(CONV-035: `docs/` and the CHANGELOG attach to it).

**Guard** : a reserved word that appears in no grammar production that refuses it, to be
written.

**Severity** : 🟢 (surface quality; no compile or memory fault).

**Depends on** : `§252` (reserved word everywhere, silent diagnostic).

### §848 — A `catch` clause already covered by an earlier clause is accepted and never runs 🟢

```axle
exception IoErr {}
exception NotFound : IoErr {}
fn open(n : i32) : i32 ! IoErr { if (n == 1) { throw NotFound(); } return 0; }
fn main() : i32 {
    try { open(1); }
    catch e : IoErr { println("base caught"); }
    catch e : NotFound { println("sub caught"); }   // never reached, no diagnostic
    return 0;
}
```

**Repro** : the program above compiles and prints `base caught`. The second clause is dead
code that nothing reports, whereas `docs/public/language/conventions.md` asks to catch « the
most specific subtype first ».

**Cause** : no check compares a clause with the clauses that precede it.
`exception_check` verifies that what is raised is covered; `CallEffectPass::frame_ranks`
(`crates/2-sema/axle_sema_passes/src/hir_analyses/effects/call_effects.rs`) takes the union of the
ranks of all the clauses. Neither asks whether a clause's ranks are already among those of
the earlier clauses. A `match` has this rule (« arm is unreachable »), a `catch` does not.

**What blocks** : nothing structural. The ranks already exist (`catch_ranks`: a class maps
to the ranks it covers, descendants included). A clause whose ranks all lie in the union of
the earlier clauses is dead; a multi-catch `X | Y` is judged member by member (the clause is
dead only if all its members are; a single covered member remains to be reported). What is
left is to choose the code: a dedicated message rather than the generic E0001.

**Where** : `crates/2-sema/axle_sema_passes/src/hir_checks/exceptions/`,
`crates/2-sema/axle_sema_passes/src/hir_analyses/effects/call_effects.rs` (`frame_ranks`, `catch_ranks`).

**Docs** : `docs/internal/language/exceptions.md`, `docs/public/language/conventions.md`.

**Guard** : a `compile_fail` (the child clause after the parent) and a `compile_pass` (the
child first, then the parent); a multi-catch of which only one member is covered.

**Severity** : 🟢 (silent dead code; the program does what its order says).

### §849 — `use … as Alias` is ignored when the imported name is a type 🟢

```axle
use std::collections::HashMap as Map;
fn main() : i32 {
    let m = new Map<string, i32>();   // E0014 « Undefined type: Map »
    return 0;
}
```

**Repro** : the program above is refused. The page `docs/internal/language/modules-and-imports.md`
nonetheless says that `as` « renames whatever the leaf bound — a symbol or a module alike ».

**Cause** : `on_use` (`crates/2-sema/axle_sema_lowering/src/hir_builder/pre_passes/preregister_ids.rs`)
stores the alias → original-name pair through `register_import_binding` (`passes/mod.rs`)
in `imports_by_name`. The only reader of this table is call resolution
(`IdTable::lookup_import`, read by `hir_builder/ctx/callable.rs`): the resolution of a type
name never consults it, so the alias does not exist as a type.

**What blocks** : the resolution of a type name (`lookup_type`, `hir_builder/tables/names.rs`
and `hir_builder/ctx/lower_ctx.rs`) must read the import table before it returns E0014. A
stdlib class is synthesised under its original name (`synthesize_imports`): the alias must
name that same `TypeId`, and never cause a second synthesis.

**Where** : `crates/2-sema/axle_sema_lowering/src/hir_builder/pre_passes/` (`preregister_ids.rs`, `mod.rs`,
`use_tree.rs`), `crates/2-sema/axle_sema_lowering/src/hir_builder/tables/names.rs`.

**Guard** : a `compile_pass` that names the type by its alias in an annotation, a `new` and a
generic argument; a `compile_fail` where the alias clashes with a local type (E0003).

**Severity** : 🟢 (a clean refusal; the docs promise the opposite).

### §850 — A function that carries the name of an imported symbol produces a « compiler bug » message 🟢

```axle
use std::io::File;
fn File() : i32 { return 1; }
fn main() : i32 { return File(); }
```

**Repro** : three diagnostics for a single fault:
`E0001 internal: pre-registration pass did not register top-level fn File; this is a compiler
bug — please report it`, then `E0003 Duplicate declaration: File`, then `E0002 Undefined function:
File` on the call.

**Cause** : `RegisterVisitor::on_function` (`hir_builder/pre_passes/preregister_ids.rs`) reserves
the slot, then `reg_fn` (`hir_builder/pre_passes/mod.rs`) finds the name taken by the import: it
signals E0003 and returns **without** registering the name. `LowerDeclarationsVisitor::on_function`
(`hir_builder/pre_passes/lower_decls.rs`) then does not find the reservation and concludes to a
bug of the pre-pass (`SemanticError::pre_pass_missing`).

**What blocks** : the second pass cannot tell « no reservation, because a duplicate was
already reported » from « the pre-pass skipped the declaration ». The refusal must travel
with the reservation (a reservation marked as refused, or the slot filed under the name
despite the duplicate), so that the second pass stays silent. The six other sites of
`pre_pass_label` (types, globals, …) must be checked for the same shape.

**Where** : `crates/2-sema/axle_sema_lowering/src/hir_builder/pre_passes/{preregister_ids,mod,lower_decls}.rs`,
`crates/2-sema/axle_sema_core/src/error/msg/internal.rs` (`pre_pass_missing`).

**Guard** : a `compile_fail` that expects E0003 alone for the shape above, and one per kind of
declaration (class, struct, global) named like an import.

**Severity** : 🟢 (a program refused for good reason, with a diagnostic that blames the compiler).

### §853 — A `void` parameter type is accepted 🟢

```axle
fn f(x : void) : i32 { return 1; }
fn main() : i32 { return 0; }
```

**Repro** : the program compiles. `docs/public/language/tour.md` (« Primitive types ») reserves
`void` for the return type: « never a value ». Elsewhere, `void` is refused as a value
(`Box<void>`: E0001 « no flat ABI representation » ; `cast_void_operand`).

**Cause** : the lowering of a parameter (`crates/2-sema/axle_sema_lowering/src/hir_builder/function/lower_param.rs`)
resolves the type without refusing `HirType::Unit`.

**What blocks** : nothing; choose the message, modelled on `cast_void_operand`. Check the other
places where a value type is expected: field, `let x : void`, element `void[]`, generic type
argument.

**Guard** : a `compile_fail` per place.

**Severity** : 🟢 (an absurd program accepted; the caller cannot pass it anything).

### §854 — A static field or an enum variant reached through `.` gives « Undefined variable » instead of E0027 🟢

```axle
class P { pub static K : i32 = 3; pub static fn make() : i32 { return 1; } }
enum Color { Red, Green }
fn main() : i32 {
    let a = P.make();     // E0027 « must be reached with `::` », hint `P::make(...)`: correct
    let c = Color.Red;    // E0002 « Undefined variable: Color » + E0016 « Field `Red` not found on type `(non-object type)` »
    return P.K;           // E0002 « Undefined variable: P » + E0016
}
```

**Cause** : two doors for the same gesture. `method_call`
(`crates/2-sema/axle_sema_lowering/src/hir_builder/expr/dispatch/calls/method.rs`) first tries a static
receiver and returns `static_access_via_dot` (E0027, `error/msg/oop.rs`). `field_access`
(`hir_builder/expr/access_grp/access.rs`) first converts the receiver as an expression: the
type name fails as a variable (E0002), and the field lookup cascades into E0016, for want of
an `Error` type on the receiver.

**What blocks** : the field door must ask the same question as the method door (does the name
before `.` designate a type or an enum?), ideally through the same function, so that the two
doors no longer diverge.

**Where** : `hir_builder/expr/access_grp/access.rs` (`field_access`),
`hir_builder/expr/dispatch/calls/method.rs`, `error/msg/oop.rs`.

**Guard** : a `compile_fail` for `Color.Red` and one for `P.K`, each expecting E0027 alone.

**Severity** : 🟢 (a correct refusal, with a wrong code and message).

### §855 — E0004 has two meanings: writing an immutable binding, reaching a non-visible member 🟢

```axle
class C { x : i32; C() { self.x = 1; } }
fn main() : i32 {
    let n = 1;
    n = 2;                 // E0004 « Cannot assign to immutable variable 'n' »
    let c = new C();
    return c.x;            // E0004 « Cannot access field `x` of `C` - it is unmarked, … »
}
```

**Repro** : two unrelated faults under the same code. The catalogue states it as is
(`docs/internal/errors/catalogue.md`: « Cannot assign to immutable / access violation »), and
`docs/internal/sema/checks/visibility.md` (« E0004 ») documents it. A reader who sees E0004 on a
**read** looks for a write. The case is frequent: an unmarked class member is private, and
reading it from outside is one of the first errors of a newcomer.

**Cause** : `field_not_visible` and `method_not_visible` (`crates/2-sema/axle_sema_core/src/error/msg/access.rs`)
were given the immutability code (`error/msg/name.rs`).

**What blocks** : a decision. A stable code is a contract (`ErrorCode::stable_id`, the
`compile_fail` samples that expect it, the payload the LSP reads). Separating them means
minting a visibility code, migrating the two factories, the samples that expect E0004 for a
visibility error, the catalogue and `docs/public/errors/`.

**Where** : `crates/2-sema/axle_sema_core/src/error/msg/access.rs`, `crates/2-sema/axle_sema_core/src/error/code.rs`,
`docs/internal/errors/catalogue.md`, `docs/public/errors/`.

**Guard** : the visibility `compile_fail` samples re-pinned on the new code.

**Severity** : 🟢 (correct diagnostic text, misleading code).

## Conventions

### §344 — The receiver leaks when the result is a projection of it 🟢

A function that returns the result of an accessor called on a local that dies
(`fn grab() : i32[] { let h : Holder = make(4); return h.take(); }`, with
`take(self) : i32[] { return self.buf; }`) leaves the buffer without an owner: `grab`
keeps `h` alive because the result points into it, so the buffer is not released with it;
and the caller receives a result classified as borrowed, which it does not release either.

The forms where the accessor is consumed within the receiver's scope are balanced
(`let b = h.take(); return b[0];`, `return h.take()[0];`): the buffer leaves with `h`.

**Where** : `crates/2-sema/axle_sema_passes/src/hir_passes/memory/drop_insertion/walk/exit_retention.rs`
(what the exit keeps alive), the return summary of the function
(`hir_analyses/shared/return_summary.rs`).

**Docs** : `docs/internal/sema/transforms/drop-insertion.md`.

**Repro** : `grab()` above called a hundred times under `axle build -O 0 --alloc-stats`:
a hundred allocations, zero releases; the value read is correct.

**What blocks** : a language decision before any code. Returning a view into a local that
dies is exactly what **E0513** refuses for a borrowed binding; the kernel's reach relation
now knows that the result points into `h`. Two outcomes: refuse the form (E0513, a breaking
change, to be announced), or transfer the field (the summary of `grab` becomes « returns an
owned value », and `h` is released without its field), which is safe only if the class has
no destructor that reads this field.

**Guard** : a sample of the `grab` shape, `compile_fail` or balanced depending on the outcome.

**Severity** : 🟢 (leak, never a wrong release).

**Depends on** : none.

### §345 — Generic supertraits have no type arguments 🟢

A supertrait edge carries no type arguments, and a contract slot that names a generic class
on the trait's parameter is not bound.

**Where** : `crates/2-sema/axle_sema_passes/src/hir_checks/traits/` (`edge_arity.rs`,
`trait_conformance.rs`).

**Docs** : `docs/internal/sema/typing/traits-and-generics/traits.md` (« Limits »).

**Repro** : the `extends` edge records no argument, so a wrong implementation passes `axle check`:

```axle
trait Source<T> { fn pull(self) : T; }
trait Named<T> : Source<T> { fn name(self) : i32; }
class S : Named<i32> {
    pub fn pull(self) : string { return "x"; }   // should be i32
    pub fn name(self) : i32 { return 2; }
}
fn main() : i32 { return 0; }
```

The second defect — a slot that names a generic class on the trait's parameter,
`trait Source<T> { fn items(self) : ArrayList<T>; }` — is refused today by E0014
(`Undefined type: T`) at the trait declaration.

**What blocks** : `edge_args_of` exists only for a class's trait lists, not for `extends`.

**Guard** : to be written — a `compile_pass` of the repro, and a `compile_fail` for a
supertrait argument of the wrong arity.

**Severity** : 🟢 (a surface refused or left unbound, no corruption).

**Depends on** : none.

### §351 — An instance name is a string the resolver must re-read 🟢

A nested occurrence (`Shared<Model<i32>>`, `Model<i32>[]`) is rewritten into an instance
name by `instantiate_nested_generics`, then `ResolveCtx::resolve` looks this name up in the
crate's name table. The fragility is this round trip through a string: any whole-program
memoised fact whose per-crate projection is recorded only on the creation path reopens the
defect, and it appears as an E0014 on a well-written type.

**Where** : `crates/2-sema/axle_sema_lowering/src/hir_builder/types/mod.rs` (`instantiate_nested_generics`,
`named_instance`), `crates/2-sema/axle_sema_lowering/src/hir_builder/ctx/generics.rs` (`cached_instance`,
`remember_instance`), `crates/2-sema/axle_sema_lowering/src/hir_builder/stdlib_class/instantiate/build.rs`,
`crates/2-sema/axle_sema_lowering/src/hir_builder/tables/names.rs` (`bind_instance_name`).

**Docs** : `docs/internal/sema/lowering/stdlib-class-synthesis.md` (« Generic instantiation »).

**Repro** : the matrix in `crates/2-sema/axle_sema/tests/pipeline/workspace.rs` (shape × nesting
shape × direct, transitive or stdlib dependency).

**What blocks** : the right design carries the resolved `HirType` through
`instantiate_nested_generics` instead of rewriting it into a name; today the cache and the
name table are held together by a single door (`cached_instance` / `remember_instance`) and
a loud failure (E0001), not removed.

**Guard** : `test_named_instance_unregistered_name_reports_internal_error` and the matrix.

**Severity** : 🟢 (no valid program is refused today).

### §354 — A dependency's trait default is refused as long as its body names something other than `self`, its parameters and their members 🟡

The default of a trait declared by a dependency crate is grafted onto the declarer of
the depending crate, but its body is lowered into the namespace of that latter crate: only
a body made of literals, of `self`, of parameters and of members reached through them is
carried (`BodyShape`). Any other body (a call to a free function of the trait's crate, a
type written by name, a `let`, a `for` loop) and any generic trait are refused by E0026
`trait_default_not_carried`. Two other forms remain without a graft: a generic class
instance that omits a default (judged by its template, its dispatch row stays short), and a
class written before the `use` that imports the trait (pass 1 walks in source order;
E0026 `trait_default_unavailable`).

**Where** : `crates/2-sema/axle_sema_lowering/src/hir_builder/type_def/trait_default_carry.rs`,
`.../type_def/trait_source.rs`,
`crates/2-sema/axle_sema_passes/src/hir_checks/traits/trait_conformance.rs`.

**Docs** : `docs/internal/sema/typing/traits-and-generics/traits.md` (Limits).

**Repro** : a dependency `pub trait W { fn m(self) : i32; fn f(self) : i32 { return helper(); } }`
with `pub fn helper() : i32 { return 3; }`, and a `class C : W { pub fn
m(self) : i32 { return 1; } }` in the application: E0026 on `C`.

**What blocks** : lowering the body into the namespace of the crate that declares the trait.
The local view of `IdTable` is emptied between two crates (`clear_crate_view`) and has no door
to set it aside and restore it for the duration of a body; without one, a name in the body is
read in the wrong crate (capture), hence the refusal rather than the lowering.

**Guard** : `test_dependency_default_naming_a_free_function_is_refused_not_dropped` and
`test_generic_dependency_trait_default_is_refused_with_its_reason`
(`crates/2-sema/axle_sema/tests/pipeline/workspace_traits.rs`).

**Severity** : 🟡 (a library's rich default must be rewritten in the declarer).

## Codegen — caches, IR and emission

### §414 — TLS: all failures indistinguishable, negative timeout unspecified 🟢

An invalid certificate, a handshake timeout, a network reset and an unknown handle all answer
`TLS_ERROR = -1`, the only distinction being the text of `tlsLastError()` (256 bytes,
truncated) — telling « certificate expired » (not retryable) from « timeout » (retryable)
forces parsing an English message. Moreover, a negative `timeoutMillis` is treated as
« 0 = infinite wait » without being documented.

**Where** : `crates/5-stdlib/axle_tls/src/lib.rs` (the `TLS_ERROR` returns), `axle_tls/src/stream.rs`
(`timeout_millis > 0`), surface `axle/net/tls.axle`.

**Docs** : `docs/internal/stdlib/net.md`.

**What blocks** : the error classification needs a new return enumeration (a second channel:
structured code + message), hence a change to the shim's ABI — to be decided like §0.0.

**Guard** : a test of the shim that distinguishes at least « certificate » from « timeout »
without reading the message.

**Severity** : 🟢 (degraded diagnostic, undocumented timeout).

**Depends on** : the same shim, another return code.

### §417 — `#[axle_native]`: no panic → exception net in front of the C ABI 🟢

The proc macro does exactly `#[no_mangle] pub extern "C" #sig #block`: no `catch_unwind`, no
conversion of a panic into an `AxleException`. Any `unwrap`, out-of-bounds index or checked
arithmetic that would panic in one of the ~150 shims aborts the process instead of raising
the declared exception. The exit doc of `channels.rs` promises « never a panic » with no net
that requires it; no reachable panic was found in the shims visited, but nothing prevents
introducing one in the next PR — the macro is where a net costs zero to the caller.

**Where** : `crates/5-stdlib/axle_stdlib_macros/src/lib.rs` (the expansion of the macro).

**Docs** : `docs/internal/stdlib/surface-convention.md`.

**What blocks** : a `catch_unwind` in the macro requires deciding the exception code that
represents « internal default of the shim » (a dedicated class or the generic exception) and
its cost on hot paths — it is a surface choice, not a local fix.

**Guard** : a test of the macro: a shim that panics raises the dedicated exception instead of
aborting.

**Severity** : 🟢 (hardening — open class, no live panic found).

**Depends on** : §418 (the other missing guard of the same boundary).

## #glm — GLM audit, pass 3 (2026-11-01)

*The probes left open by pass 2 are settled here: probe 1 is the missing poll of a native
without `!` (fixed since), probe 2 is closed with no finding (the coverage promise of
`HandleOrigins::minters` holds — the Index/TupleInit/Ternary/Match forms are walked to any
depth), probes 3 and 4 are the binder double free (fixed since) and the `Nullable as ptr`
cast. These three, replayed, have joined the body of the file; what remains here are the two
overload findings and the rest of the pass.*

## #glm — GLM audit, pass 4 (2026-11-01)

*Four agents in the remote corners: machine_lowering + auto_vectorize read in full, the giant
idioms, the codegen corners never swept, and the sema↔codegen contract at the scale of the 18
stamped facts (the table lives in §457 in `reference.md`). The probes of pass 3 are closed: the
candidate double free of the break-through-two-try is falsified (clean
`caught_exception_owners` cycle), the class vector field is capped by `claimable_align`, the
integer reassociation of reductions is exact (the language wraps).*

### §433 — Generic instantiation loses the unwind snapshots: the frame's owned locals leak on the raising path of stdlib generics 🟡

The `unwind_cleanups` field is carried on the node precisely because a table keyed by id does
not survive monomorphisation — the doc of `CallEffect` states it as a leak of every owned local
of the frame. But the carry on the node does not survive the metadata boundary:
`CallSiteFacts` is `#[serde(skip)]`, so the exported body of the stdlib build loses the
snapshots. In the user program, `drop_insertion` does `if f.carried_body { continue; }` and no
other writer of `set_node_unwind_cleanups` exists. The reader — codegen's unwind edge
(`effect.unwind_replay()`) — therefore reads `NOTHING_TO_REPLAY` on every raising call of an
instantiated method of `HashMap` / `ArrayList` / `HashSet`: the owned locals of the instance's
frame leak on the raising path. It is the exact leak the field's design was meant to make
impossible.

**Where** : `crates/0-base/axle_hir/src/expr/calls/call_effect.rs` (the `#[serde(skip)]`),
`crates/2-sema/axle_sema_passes/src/hir_passes/memory/drop_insertion/driver.rs` (`carried_body` refused),
`crates/5-stdlib/axle_stdlib/build_modules/metadata.rs` (the export).

**Docs** : `docs/internal/sema/transforms/drop-insertion.md`,
`docs/internal/codegen/lowering/exceptions.md`.

**Repro** : a stdlib generic method one of whose inner calls is a raising site with an owned
local at the point of the call (a temporary string living across a call that raises, or a
bounds fault treated as a raising site by `axle_sema_facts::cfg::unwind`), instantiated and
called inside a `try` — under `--alloc-stats` in a loop, the raising path leaks.

**Verified state** : latent. In `ArrayList`, `HashMap` and `HashSet`, the only raises are four
`throw`s written at the head of methods (`elementAtChecked`, `replace`, `removeAt`), before any
owned local, and a `throw` carries its retained levels on the statement, which serialises. No
carried generic method today calls a raising function with a live owned local: the leak waits
for the first one that does.

**What blocks** : either drop the `skip` on `unwind_cleanups` (the statements already serialise —
the drops of the normal path do travel), or have `unwind_stamp` re-stamped on the `carried_body`
(the snapshot is a function of the body, already final in the instance). Runtime visibility
depends on a raising site with owned locals in a carried body — probably via bounds faults, to
be confirmed by execution.

**Guard** : a test « instance of a generic class, raising call in the method, owned local at the
site » comparing the replay of the original and of the instance.

**Severity** : 🟡 (leak on the raising path, never a wrong release).

**Depends on** : none.

### §435 — A thread prepared by `Thread::create` and never started leaks its argument block 🟢

A launch that its door refuses returns what it had been handed: each door receives the
resume function of the block it publishes and calls it before raising
(`LaunchReclaim::refuse`), including at the `run()` of a prepared thread. What remains is
the thread prepared by `Thread::create` whose `run()` is never called: its entry is discarded
with the table at the end of the thread that filed it, and the block and the arguments handed
over (a `Shared` count raised, a transferred value) leak.

**Where** : `crates/4-runtime/axle_runtime/src/concurrency/task/table.rs`
(`UnstartedThread`), `crates/4-runtime/axle_runtime/src/concurrency/thread/os_pair.rs`
(`axle_thread_create`).

**Docs** : `docs/internal/codegen/lowering/concurrency.md` (« A launch the door refuses »).

**Repro** : `let t = Thread::create(worker, sharedObj);` without `t.run()`, in a loop inside a
worker thread that ends: the object keeps a raised count and the block is never released.

**What blocks** : deciding where the resume runs. It executes the program's destructors; when a
thread's table is destroyed, the state those destructors read (task table, arena, per-thread
cells) is being taken down. The right point is the scope exit of the unstarted `Thread` handle,
on the sema side, as for an abandoned task handle (§280).

**Guard** : a runtime test that files a thread, does not start it, and counts the call of the
resume at the chosen point.

**Severity** : 🟢 (leak, never a wrong release).

**Depends on** : §280 (the abandoned handle), §174.

## Evidence and context

*Recorded on 2026-10-24, on `target/debug/axle.exe` rebuilt after the rework of sema and
codegen. An entry above is open only if a line of this table confirms it; a path cited above
has been updated against the tree.*

### Verdict per entry

| id | Verdict | Evidence |
|---|---|---|
| `§280` | open, declared copy fixed | `let g = spawn work(); let h = g;` now emits a `cancel_future_handle` on the owner (`Flow::rebind`, `Flow::revive_release`, `walk/alias.rs` ; guards `test_abandoned_handle_copy_*` in `handles/abandoned.rs`). Remain open: the assignment `h = g;` (lifetimes not ordered) and `let fs : Future<i32>[] = [ spawn work(), spawn work() ]; await fs[0];`, which emits no cancel for `fs[1]` — the release is indexed by `LocalId`, so there is no element. |
| `§108` | open | `HANDLE_RAW_INDEX_METHOD = "rawHandle"` (`naming/handles.rs:50`) ; `ReleasedElsewhere::index_escaped` (`axle_sema_facts/src/ownership/locals/released_elsewhere.rs`) ; guard `handle_release_hir.rs::test_a_handle_whose_index_is_read_out_is_released_by_nobody` present. |
| `§0.0` | open | `ResultDrop` carries only `None`, `String`, `Shared`, `Owned` (`coro/types.rs:30-58`), and its doc says that an array releases nothing; `SlotDrop::from_abi` decodes `SLOT_DROP_ARRAY` for a frame field only. |
| `§174` | open | `launch_result/proofs.rs`, `handover/fate.rs::thread_result_walk` (l. 93) present; the three tests cited exist (`handover/tests.rs`, `launch_result_ir.rs` ×2); the two `string` result samples exist under `tests/samples/compile_pass/memory/`. |
| `§340` | open | `axle check` on the repro: `E0001 class ListIterator is not generic`. Guard `compile_fail/generics/mutual_generic_cycle.axle` added. |
| `§281` | open | `KEYWORDS` contains `type`, `drop`, `malloc`, `free` (`keywords.rs:31,61,63,64`) and `of` (l. 87); `let of : i32 = 1;`: « expected an identifier, found `of` ». |
| `§344` | open, not replayed | The pass has no notion of a projection result (`own_arg_temps.rs`: a field read « names a storage that its container owns », test `test_owes_release_refuses_a_field_projection`). My attempt (`take()` followed by `drop b`) double-releases because `h` already releases the buffer: it does not reproduce the receiver leak. |
| `§345` | open, repro replaced | `trait Named<T> : Source<T>` with `pull(self) : string` for `Named<i32>`: `✓ Check successful`. The `ArrayList<T>` slot in a trait is refused by E0014 at the declaration. |
| `§351` | open | `instantiate_nested_generics` → `named_instance(ctx, pretty: String, …)` (`types/mod.rs:204`) ; the test `test_named_instance_unregistered_name_reports_internal_error` exists (`types/tests.rs:92`). |
| `§354` | open | `trait_default_not_carried` (`error/msg/oop.rs:111`, reasons `carry_reason::*`) ; `trait_default_carry.rs` ; the two tests cited exist (`src/tests/workspace_traits.rs`). |

### Context of the file moves

The pass `drop_insertion` is ordered by responsibility (`program/`, `ledger/`,
`bindings/`, `walk/`, `reclaim/`, `fields/`, `handles/`, `elements/`, `unwind/`). The paths
this page cited before 2026-10-24 read as follows:

| Former path (`drop_insertion/…`) | Current path |
|---|---|
| `future_handle.rs` | `handles/abandoned.rs` |
| `collectors.rs`, `owned_object.rs` | `program/collectors.rs`, `program/owned_object.rs` |
| `release.rs` | `ledger/release.rs` |
| `own_params.rs` | `bindings/own_params.rs` |
| `handle_decl.rs` | `walk/decl.rs` |
| `elem_ownership.rs`, `fresh_arrays.rs` | `elements/elem_ownership.rs`, `elements/fresh_arrays.rs` |
| `field_store.rs`, `field_plan.rs` | `fields/field_store.rs`, `fields/field_plan.rs` |

Sema's workspace tests live under `crates/2-sema/axle_sema/tests/pipeline/`
(`workspace.rs`, `workspace_traits.rs`), not under a `tests/` at the root.

### §515 — A value type cannot be shared: `share a` on a struct is the intended door, and it is refused

`share a`, `share P { … }` and `Shared<P>` on a struct or an enum are refused by sema with
**E0789** (`error/msg/oop.rs`, checked by `hir_checks/types/shared_value_type.rs`), whose hint
says to declare a `class`. The refusal is a stop-gap, not the design: a struct has a single owner
(`§507`), and `share a` is meant to be the planned door to several.

**Decision**: implement it. `share a` moves the struct into a shared block (refcount header +
the bytes inline), without a copy; `s.x` reads and writes through the handle; at zero, the
struct's synthesised destructor runs on the payload's address (`StackDtor` already exists),
then the block is released. As with a class, the payload is not synchronised: it is
`synchronized` that protects it.

**What remains open**: `unshare` returns `S | null`, and a struct that owns a resource cannot
be nullable (`E0001`, see `types.md`): its return shape is to be decided.

**What blocks**: codegen assumes a class pointer where a struct is an inline aggregate
(`axle_codegen_lowering/src/alloc/transitions.rs`, `emit_share_owned`), so removing the refusal without the
shared-block layout brings back an internal codegen error.

**Guard**: the `compile_fail` for E0789 stays until the implementation lands; then a
`compile_pass` that shares a struct, written through one handle and read through the other.

**Where**: `crates/3-codegen/axle_codegen_lowering/src/alloc/transitions.rs`
(`emit_share_owned`), `crates/2-sema/axle_sema_passes/src/hir_checks/types/shared_value_type.rs`
(the refusal to lift), `crates/2-sema/axle_sema_lowering/src/hir_builder/expr/mem/` (the `share` verb).
**Size**: M. **Severity**: 🟡.
**Depends on**: §507.

### §841 — A value stored afterwards in a field that a struct literal carries sometimes stays unreleased 🟢

```axle
class Node {
    pub n : i32;
    Node(n : i32) { self.n = n; }
}
struct Two {
    a : Node;
    b : Node;
}
fn keep(n : i32) : Node { return new Node(n); }
fn twice(n : i32) : i32 {
    let named : Node = keep(n);
    var two : Two = Two { a: new Node(n), b: named };
    two.b = new Node(3);
    two.b = new Node(4);
    return two.a.n + named.n;
}
fn main() : i32 {
    var t : i32 = 0;
    for (r of 0..100) { t = t + twice(2); }
    return t - 400;
}
```

**Repro** : `axle build repro.axle -O 0 --alloc-stats`, then run the binary → one allocation per
call stays unreleased (the `new Node(3)` that the second store moves).

**Cause** : a store of a new object into a carried field takes over the field
(`drop_insertion/walk/carried_fields.rs`, flag raised while the field carries the value of another
name), but never releases what it displaces: the field is set aside from the field plan for the
whole program as soon as a literal carries it (`fields/disqualifier.rs`, `disqualify_carried_fields`),
so no proof says that the taken-over value has not been given elsewhere since. Two neighbouring
forms leak for a close reason: a buffer or a `string` stored in a carried field (the allocation
tier of a buffer is a routing stamp that the shape of the store does not show), and a store left
as the value of a block (the flag is raised before it).

**Lead** : in `FieldDisqualifier`, separate the disqualification « carried by a literal » from the
one « the value escapes », then release the field's snapshot under `if (!flag)` when only the
first holds.

**Guard** : the form above as a sample in `compile_pass/memory/`, held by `alloc_balanced`, and an
`assert_drop_count` case in `axle_cli/tests/integration/drop_releases.rs`.

**Severity** : 🟢 (leak, never a double release).

### §862 — An array field whose value enters a struct literal once no longer ever releases what a store displaces 🟡

```axle
pub struct Planes {
    data : f32[];
}
pub class Frame {
    kept : f32[];
    lent : f32[];
    Frame() {
        self.kept = new f32[1];
        self.lent = new f32[1];
    }
    pub fn growKept(mut self, n : i64) : void { self.kept = new f32[n]; }
    pub fn growLent(mut self, n : i64) : void { self.lent = new f32[n]; }
    pub fn planes(self) : Planes { return Planes { data: self.lent }; }
}
fn main() : i32 {
    let frame : Frame = new Frame();
    for (k of 0..30) {
        frame.growLent(10000000 + (k as i64));    // growKept: each old array is released
    }
    let p : Planes = frame.planes();
    return (p.data.length as i32) - 10000029;
}
```

**Repro** : a program of its own (the same program, each element written so
that the pages are committed). `axle build -O 3`, then the binary without argument: peak at
1,109 MB (the 30 arrays of 40 MB of `lent` all remain); with an argument (`kept`, same declaration,
same stores): 77 MB. `AXLE_OWNERSHIP_AUDIT=1 axle build` lists each store of `lent` as
`Leaked { reason: DisplacedValueShared }`. Observed with `axle 0.23.0`.

**What shows up in a real program** : a rendering demo. Its resolution regulator
enlarges the computed image in steps (`LumenFrame.fit`, `LumenPost.fit`, `LuxUpscale.fit` replace
their buffers while growing); the buffers are also stored in literals (`FilterPlane { pos: self.pos, … }`)
or returned by a guarded accessor (`return self.hdr`). Each step leaks everything it replaces:
+150 MB at each corner of the world where the load drops, 900 MB reached while playing. In the IR
of `LumenFrame.fit`, only `drawn` (never sent out of the object) has its `__axle_runtime_huge_free`;
`hdr`, `cur`, `alb`, `pos`, `sid` and the two `FrameSet` are stored without releasing anything.

**Cause** : the field plan (`drop_insertion/fields/field_plan.rs`, condition 3) sets aside, for the **whole
program**, a field whose value is « aliased outward » somewhere: in a literal
(`fields/disqualifier.rs`, `disqualify_carried_fields`, `disqualify_escaping`), through an accessor
`return` whose result is guarded (`accessor_views.rs`), in a binding or a moved argument. A field
that is set aside sees each store classified `DisplacedValueShared`, a declared leak: this is
intended (releasing a value that another name still reads would be a use-after-free), but nothing
tells the author, and the cost is not bounded. The literal is the underlying reason: a struct is
copied, each copy holds the array, and the plan does not follow where the copies go; a read that
lives only for the time of a loop (the literal that the caller consumes before the next store) is
therefore enough to set everything aside.

**Lead** : (a) a diagnostic, at least a warning on the store, when a field of an array, object or
`string` type is classified `DisplacedValueShared`, naming the exit that set it aside (the literal,
the accessor's line): the author would know what to rewrite; (b) restrict condition 3 to the exits
that can survive a store, as `AccessorViews` already does for an accessor whose result lives only
in an expression or a local that no writer of the field can outlive: a literal returned by a
read-only `self` method, which the caller does not keep beyond a store, should not set the field aside.

**Workaround on the program side** : keep the buffers in a dedicated owning class and replace the
whole object (`self.bufs = new Bufs(n)`, the literals reading `self.bufs.data`): the field `bufs`
never leaves, the old object is returned and its destructor releases its arrays (measured: 154 MB at
peak for two live 40 MB arrays, one thread holding the object through a trait). Or allocate only
once, at the maximum size.

**Guard** : the form above as a sample in `compile_pass/memory/`, held by `alloc_balanced` once lead
(b) is coded; for (a), a diagnostic test on the same shape.

**Severity** : 🟡 (unbounded leak in a real program, never a double release).

### §842 — The payload of an enum field of a struct is never released 🟢

```axle
class Log { pub n : i32 = 0; }
class Node {
    pub v : i32;
    log : Shared<Log>;
    Node(v : i32, log : Shared<Log>) { self.v = v; self.log = log; }
    drop() { self.log.n = self.log.n + 1; }
}
enum Slot { Empty, Full(Node) }
struct Pair { s : Slot, k : i32 }
fn local_only(log : Shared<Log>) : i32 {
    let p : Pair = Pair { s: Slot::Full(new Node(1, log)), k: 2 };
    return p.k;
}
fn main() : i32 {
    let log : Shared<Log> = share new Log();
    let a : i32 = local_only(log);
    return log.n + a - 3;
}
```

**Repro** : `axle build repro.axle -O 0 --alloc-stats`, then run the binary → the `drop()` of the
`Node` does not run (non-zero exit), one allocation without a release. The same happens when the
literal is passed to an `own` constructor parameter (`self.p = own p`).

**Cause** : `synth_destructors` writes the teardown of the enum field `Pair.s` as a candidate, and
`enum_teardown::prune` removes it because the field plan does not prove it: a field becomes a
candidate there only through a store (`self.f = …`), and a struct field is written only by literals
(`fields/disqualifier.rs`, which does not count a literal as a store). An object field of the same
struct is released, by contrast, through another path (`owned_field_cleanup`).

**Lead** : make an enum field of a struct that only literals write a candidate when every literal
takes it (`LiteralTakeover::taken`), and disqualify it as soon as a literal carries it.

**Guard** : the form above as a sample in `compile_pass/memory/` with `EXPECTED_EXIT: 0`, held by
`alloc_balanced`.

**Severity** : 🟢 (leak, never a double release).

### §864 — A struct or a `pub(file)` method declared further down the file cannot be found 🟢

```axle
class Walker {
    pub fn ray(self) : Ray { return Ray { ox: 1, oy: 2 }; }
}
struct Ray { ox : i32; oy : i32; }
```

**Repro**: `axle check` → E0016 « Field `ox` not found on type `Ray` », for each field. Moving the struct above the class fixes it. Same order dependency for `pub(file)`: a class declared higher up can neither call a `pub(file)` method of another class nor read its `pub(file)` field. Reported by a game engine.

**Cause**: the fields and visibility of a type are read while bodies are lowered, before the declaration further down is registered.
**Lead**: register the shape of each type (fields, visibilities) before lowering a body, as function signatures already are.
**Guard**: the repro compiles; a class declared higher up calls a `pub(file)` method of a class declared lower down.
**Severity**: 🟢 (wrongful refusal, avoidable by reordering).

### §860 — A diagnostic does not say which crate a same-named trait comes from 🟢

With two `Shape` traits (one in the dependency `geo`, one in `app`), the messages name `Shape` without the crate:

| Write | Message today |
|---|---|
| an object of `app`'s `Shape` passed to `fn useGeo(s : Shape)` from `geo` | `Argument type mismatch: expected Shape, found Ci*` |
| both traits supply `v` for `i32` | ``i32::v` is supplied by both `Shape` and `Shape`` |

**Repro**: two projects, `geo` (lib) and `app` which depends on it, each declaring `trait Shape`; one of the two calls above.

**Cause**: rendering a type (`pretty_type`, `pretty_type_id`) writes the bare name. When two visible types share the same name, the reader cannot tell which one is expected.
**Lead**: qualify by crate (`geo::Shape`) when the name is ambiguous in the program, and only then, so as not to weigh down every message.
**Where**: `crates/0-base/axle_hir/src/pretty/mod.rs`, `crates/2-sema/axle_sema_core/src/error/msg/types.rs`
(`Argument type mismatch`), `crates/2-sema/axle_sema_core/src/error/msg/oop.rs` (`impl_method_ambiguous`).
**Guard**: a two-crate diagnostic test that requires `geo::Shape` in the text.
**Severity**: 🟢 (misleading message, never a wrong binary).

### §843 — The environment of a closure passed directly as an argument is never released at `-O 0` 🟢

```axle
fn apply(f : () => i32) : i32 {
    return f();
}
fn once(n : i32) : i32 {
    let m : i32 = n;
    let seen : i32 = apply(() => m);
    return seen;
}
fn main() : i32 {
    return once(3) - 3;
}
```

**Repro**: `axle build repro.axle -O 0 --alloc-stats`, then run the binary → one 4-byte allocation with no release per call to `once`. The HIR shows `apply(closure#N[Heap](..))`: the environment is stamped on the heap, and no release is placed for a closure bound to no name. `tests/samples/compile_pass/functions/closure_capture_escaping_heap.axle` has the same shape (`apply((x : i32) => x + bias, 2)`) and leaks likewise at `-O 0` and `-O 1`.

**Why nothing saw it**: the `alloc_balanced` sweep builds each sample at `-O 2` (`alloc_stats.rs`, `build_sample_and_run`), where LLVM removes the allocation nothing reads; the leak exists only at the levels where the allocation survives.

**Lead**: either escape keeps on the stack an environment that a call does not retain (the parameter of `apply` is borrowed), or `drop_insertion` places the release of a temporary closure after the statement that carries it. And make the sweep count at `-O 0`, where the release plan is the one sema wrote.

**Guard**: the shape above as a `compile_pass/functions/` sample with `EXPECTED_EXIT: 0`, and an `alloc_balanced` sweep that counts at `-O 0`.

**Severity**: 🟢 (leak, never a double free).

### §772 — An accessor that returns a field of its receiver leaks the receiver at `-O 0` 🟢

Since the alias verdict of the result (`HirFunction::result_alias`), a call that returns a pointer field of its receiver
is `AnyInput`: escape follows the result to the receiver, puts it on the heap, and nobody frees it. Three samples leak one extra object at `-O 0`
only (`-O 2` unchanged): `ownership/returned_field_of_a_borrowed_arg_outlives_the_call`
(2/0 → 4/0), `getter_result_relayed_through_a_local` (800/400 → 1200/400),
`buffer_parked_in_receiver_then_returned_outlives_the_call` (3/1 → 4/1).

**Lead ruled out as stated**: a kernel verdict `ResultAlias::PartOf { index }` that the escape readers (`escape/origin.rs`, `escape/collector/mod.rs`) ignore. Dangerous: the carrier may then go on the stack, owned-graph promotion then moves its children there too, and the returned field points into a dead frame. First decide (`@arch` / `@memory`) whether `PartOf` keeps the carrier on the heap, or whether the returned child must be excluded from promotion.

**Guard**: the three samples balanced at `-O 0` as well as `-O 2`, plus a sample where the carrier would be a stack candidate and the returned field read after the return (ASan or a counter).

### §775 — Four silent or unproven refusals in `drop_insertion`: leak or unproven read 🟢

1. `reclaim/store_generation.rs` `pass_release_to`: `withdraw(src)` then `claim(target, plan)` refused returns without a verdict; the storage loses its releaser (leak) and the caller classifies it `HandedOn` or `Abandoned` without knowing.
2. `decision/sites.rs` `AllocationSite::residual`: a site written into a parameter name (`InPlace::WrittenIntoParameter`) is decided `Confined` whatever the stamped escape; to be proven against `bindings/caller_owned_params`.
3. `reclaim/store_generation.rs` calls `reclaim_reassigned_local` with `StoreSite::Statement` also for the tail of a value block (`walk/rewrite.rs`); the guard of `rearm_site` only looks at scope numbers, and `alias_handoff` assumes a statement of the name's block.
4. `walk/site_decision.rs`: an array buffer moved by a path that `moved_out` does not see is classified `Confined` (to compare with `walk/exit_value.rs`).

**Guard**: one sample per point under `AXLE_OWNERSHIP_AUDIT=1` and `--alloc-stats`.

**Severity**: 🟢 for 1, 🟡 to be established for 2 to 4 (the first case leaks, the others are not demonstrated).

### §824 — Leaks probed by the re-read of `main..fix/ledger-sweep` 🟡

The fifteen suspicions of the re-read were probed (`axle build -O 0/-O 2 --alloc-stats`): none double-frees or reads a freed value. Those that remain leak; the programs are in the probes, to be taken up as marked samples. The paths are under `crates/2-sema/`.

| Leak | Program | Measure | Cause and fix |
|---|---|---|---|
| an enum payload read from a field, then passed to an `own` constructor that `ctor_inline` splices, or stored by hand in a field | `let c : Slot = h.s; let o = new Other(c);`; `o.t = h.s;` | 1 allocation, 0 releases; `let c = h.s;` alone balances | the local naming a field is loaded at every hand-off that the flow control sees (`transfers.rs`, `charge_fields_named_by`): `own` parameter, non-spliced constructor, storage that moves. But `ctor_inline` splices `new Other(c)` before the checks (a `Local` argument is a pure leaf) into `o.t = c`, and `Keep::of_stored_type` reads an enum with an owning payload as `Retained` (a copy): neither `c` nor `h.s` is loaded. `new Other(h.s)` is not spliced (a field read is not a pure leaf) and is refused by the allocation gate, which reads the declared `own`. Two gates, one verdict each. Fix: either `ctor_inline` refuses to splice an `own` parameter whose type owns a resource (as `factory_inline` refuses an `own`), or the storage gate loads the field source of an enum with an owning payload. Guard: a `compile_fail/ownership/` sample on `new Other(c)` expecting E0502, and a unit test of the same case in `flow/dependents/tests.rs` |
| a raw pointer to an element stored in a field (`h.p = &xs[0] as ptr`) | probe a8, `stored`: `fn stored(mut h : Holder) : i32 { let xs : i32[] = [3, 4, 5, 6]; unsafe { h.p = &xs[0] as ptr; } return 0; }` | local: 2 allocations, 1 release, the array's of `stored`, and `h.p` dangles after the return. An `own` parameter in the same shape follows this path since `drop_insertion` reads `&p[i]` as a read of the place (it leaked before) | not a leak: an `unsafe` contract question. Exit retention and `borrow_alias` (`drop_insertion/walk/exit_retention.rs`, `drop_insertion/walk/decl.rs`) follow a pointer to a name or an exit, not to storage in a field or an element. To decide: either the `unsafe` contract says such a pointer does not outlive the owning function (`docs/public/interop/ffi.md` says so), or storing a pointer alias keeps the owner (a leak instead of a dangling pointer). Guard: the probe as a sample, under the decision taken |
| an array of strings returned by a call then indexed on return | `let words : string[] = mk(n); return words[0];` | -O0: 1 allocation, 0 releases | `OwnedStringArrays::of` (`axle_sema_passes/src/hir_passes/memory/string_acquire/owned_arrays.rs`) does not seed a local initialised by a call; it would need the verdict that proves the callee returns an array of its own (`drop_insertion/elements/owned_array_producers.rs`) |
| an element of an owned array concatenated on return | `let words : string[] = [...]; return "x" + words[0];` | -O0: 1 allocation, 0 releases | a concatenation returns a fresh buffer, but exit retention keeps the array whose element is read into the returned value |

A launch awaited through `Async::all` also leaves its argument behind: this is the family of §538.

**Guard**: each program in `compile_pass` with `// ALLOC_UNBALANCED:` under its family; a fix removes the marker and lowers `UNBALANCED_CEILING`.

**Size**: S per line.

### §829 — Suspicions from the second re-read of the branch, to probe 🟡

Raised by the re-read and left by the reviewers for lack of proof. The probe in the last column decides; a green probe becomes a sample.

| Suspicion | Where | Probe |
|---|---|---|
| `Overwrite::AnyField` keeps `Term::Len` | `hir_analyses/bounds/relational/` | a store through a raw pointer into the header of a dynamic array, then a guard on its length |
| a refused inheritance clause is resolved a second time | `hir_builder/type_def/class_inherit.rs` (`inheritance_of`) | a class whose clause is refused: one diagnostic expected, not two |
| `call_keeps_arg` and `kept_call_args` diverge for an `async` callee | `drop_insertion/bindings/value_positions.rs`, `call_moves.rs` | an `async fn` that returns a view of its argument, launched with a named local and with `new T()`: balance expected |
| exit retention no longer holds an adopted `own` parameter | `drop_insertion/walk/exit_retention.rs` (`held_with`) | `fn f(own p: T[]) { g(p); return; }` where `g` keeps the array |
| an explicit `drop` then `return` expects a second release guarded by a flag, recognised by the name's prefix | `drop_insertion/exit_paths_tests.rs` | `let a = new T(); if (c) { drop a; } return 0;` |
| the escape rule of `StructInit` is stated by two gates with different predicates | `hir_passes/memory/escape/collector/` | a struct literal that captures a returned allocation |
| the `Borrows` refusal exists only on the decrement gate | `axle_codegen_lowering/src/alloc/refcount/dec.rs`, `inc.rs` | an increment on a borrowed parameter |
| the guard `if/while (i < xs.length)` set at construction stays valid when `xs`, whose address is taken, is rewritten through a pointer before the access | `hir_builder/bounds/**` (`invalidate_place` only sees `&xs` and a write by name) | `var p = &xs; if (i < xs.length) { unsafe { *p = ys; } s = xs[i]; }` with `ys` shorter: an « out of bounds » stop expected |

The paths are under `crates/2-sema/axle_sema/src/` except the lowerers (`crates/3-codegen/axle_codegen_lowering/src/`).

**Size**: S per probe.

---

## Open items consolidated from the audits

Open findings the `.claude/audit/` and `.claude/ideas/` documents carried, verified against the
code when they were moved here. Each entry names the guard that keeps it fixed.

### §915 — A `share` under a condition, or a `drop` nested in a `defer` of a reassigned name, leaks on the path that skips it 🟡

REPRO (not re-probed at `HEAD`; the record reports it, and the ledger entry that named it, §482, was deleted as fixed by `6ef83fe0a` before this pass): a local that a later statement reassigns, released by a `drop` inside a `defer` or `finally`; and an object `share`d under an `if` whose other branch skips it. Build each with `axle build <file> -O 0 --alloc-stats`, run it, and compare the counts: `allocs > frees` is the leak. Which of the two still leaks is not known.

**Guard**: a `compile_pass` sample per form, with `ALLOC_UNBALANCED` marked for any form that still leaks, and the `alloc_balanced` sweep.
**Where**: `crates/2-sema/axle_sema_passes/src/hir_passes/memory/drop_insertion/bindings/flagged_stores.rs`, `crates/2-sema/axle_sema_passes/src/hir_passes/memory/drop_insertion/reclaim/`.
**Size**: M
**Source**: `.claude/audit/decisions/2026-11-17-ownership-decision-centre.md` §0 (remaining table), §0.B item 4; `git show 6ef83fe0a` (deleted §482).

### §916 — An element passed to an `async fn` is judged by the sync argument rule, which ends at the call and not at the `await` 🟡

REPRO: an element of an `own` array of objects (`Node[]`) passed to an `async fn`; the caller overwrites that element before the `await` runs. Today the program is correct and alloc-balanced, so no fault is shown; the open point is which rule protects the element. The element reclaim reads the sync `retains_arg` (`elem_disqualifier`, `reclaim_lends`) where an `async` callee keeps the argument until its `await` (`retains_arg_async`). Check with `axle build <file> -O 0 --alloc-stats` after reverting the overwrite to after the `await`.

**Guard**: a `compile_pass` sample with an `await` between the call and the overwrite, alloc-balanced; a unit test that forces the async answer in the element disqualifier and sees it red.
**Where**: `crates/2-sema/axle_sema_passes/src/hir_passes/memory/drop_insertion/elements/elem_disqualifier.rs`, `crates/2-sema/axle_sema_passes/src/hir_passes/memory/drop_insertion/elements/reclaim_lends.rs`, the `retains_arg_async` reader in `axle_sema_facts/src/ownership/retention/kept.rs`.
**Size**: S
**Source**: `.claude/audit/decisions/2026-11-17-ownership-decision-centre.md` §0.B "Open doubt", §4 row 5, §2 q1 table.

### §917 — A whole-field copy held in a local stays disqualified only if the holder's release is counted as a store of the field 🟠

REPRO (not run): a class holding an owning class-typed field; `let v = h.f;`, then the holder is released (`drop h`, or `h` passed as an `own` argument), then `v` is read. The field must stay disqualified and nothing may be freed twice. Whether `FieldWriters` counts the holder's release while a view lives is not settled by reading the code. Check with `axle build <file> -O 0 --alloc-stats` and by reading the field's disqualifier verdict.

**Guard**: a `compile_pass` sample of that shape, balanced or declared, and a unit test in `fields/field_writers` that is red when the holder's release is not counted.
**Where**: `crates/2-sema/axle_sema_passes/src/hir_passes/memory/drop_insertion/fields/field_writers.rs`, `crates/2-sema/axle_sema_passes/src/hir_passes/memory/drop_insertion/fields/disqualifier.rs`.
**Size**: S
**Source**: `.claude/audit/decisions/2026-11-17-ownership-decision-centre.md` §0.G.2 (b), step G2a.

### §918 — A copy inside a carried generic body may not be counted as a holder by the field plan 🟢

REPRO (not run): a generic class with an owning field, instantiated; a carried generic body stores one of the element values into a second holder. Whether the field-plan solve includes carried bodies (`iter_user_functions`) decides whether that copy counts. Not read at 2026-11-17; still unread at `HEAD` on 2026-11-29. Check with `axle build <file> -O 0 --alloc-stats` and by reading the plan's solve inputs.

**Guard**: a `compile_pass` generic-holder sample, alloc-balanced, and a corpus assertion that the carried holder is in the solve.
**Where**: `crates/0-base/axle_hir/src/program/query/function_scan.rs` (`iter_user_functions`), `crates/2-sema/axle_sema_passes/src/hir_passes/memory/drop_insertion/fields/field_plan.rs`.
**Size**: S
**Source**: `.claude/audit/decisions/2026-11-17-ownership-decision-centre.md` §0.D.7.

### §944 — A parameter array aliased by a non-`own` local: no evidence yet whether it is rejected 🟡

The plan asks for a probe: `let a : T[] = param;` is either rejected by the ownership checker (E0504, a covered case) or accepted. If accepted, the alias gets a cleanup, and a free of the parameter buffer by the caller and by the alias is a double-free across the call boundary. The probe is not run yet; nothing in the tree pins the answer.

Repro: `fn f(p : i32[]) { let a : i32[] = p; }` — the expected answer is a compile_fail with E0504; the probe must confirm it.

**Guard**: `tests/samples/compile_fail/ownership/alias_param_array.axle` (`// EXPECT_ERROR: E0504`) if rejected; otherwise a `compile_pass` sample that frees exactly once.

**Where**: `crates/2-sema/axle_sema_passes/src/hir_checks/ownership/flow/` (the E0504 check); `crates/2-sema/axle_sema_passes/src/hir_passes/memory/drop_insertion/` (the alias cleanup, if accepted).

**Size**: S (probe), M (fix if accepted)

**Source**: `.claude/audit/proposals/codegen/codegen-unwind-consolidation.md` (step 3).

### §964 — `fuzz_sema` reproducer for a duplicate `HirNodeId` (I-SEMA-5) is not minted 🟠

A parse-clean source whose lowering mints two expression nodes with the same
`HirNodeId` is known to the fuzzer but is not committed: no minimised input is
under `crates/7-dev/axle_fuzz/regression/fuzz_sema/`, so the stable mirror
`hir_well_formed` does not hold it. The missing fact is the reproducer itself: a
fuzz run must produce the crash, then the minimised input is dropped there and
replayed by the mirror, which must fail before the root-cause fix and pass after.

**Guard**: `crates/6-tools/axle_cli/tests/integration/hir_well_formed.rs`, replaying the input dropped under `regression/fuzz_sema/`.
**Where**: `crates/7-dev/axle_fuzz/regression/fuzz_sema/` (new `.axle` file); `crates/7-dev/axle_fuzz/fuzz_targets/invariants.rs` (the oracle that fires).
**Size**: S (one reproducer, then the fix it reveals).
**Source**: `crates/7-dev/axle_fuzz/regression/README.md:L50-L60` ("Pending reproducers"); `.claude/audit/proposals/build-and-testing/FUZZING_18_05_2026.md`, Limits table.

### §981 — A `class` override is silently bypassed when the receiver is statically typed as the base 🟡

`class Chien : Animal` with an `override` method compiles and runs, but a receiver statically typed as `Animal` calls the base's method, with no diagnostic and no warning. The method is resolved statically in this case (no vtable), so the override is silently ignored. The review that found it did not replay the probe on the binary (its probe was badly written), so the exact behaviour must be re-measured first.

MINIMAL REPRO (to re-run on the binary, not yet verified): `class Animal { fn speak() : i32 { return 1; } }`, `class Chien : Animal { override fn speak() : i32 { return 2; } }`, then `let a : Animal = new Chien(); return a.speak();`. Expected exit 2; if the base method runs, exit 1.

MISSING FACT: whether the dispatch is meant to be static (a design decision) or dynamic. Either way, the minimum is a warning when an override is reached through a base-typed receiver; the choice of vtables is a separate decision.

**Guard**: a `compile_pass` sample that pins the exit code of the override call through a base-typed receiver, plus a `compile_fail` or warning fixture once the decision is taken.
**Where**: `crates/2-sema/axle_sema_lowering/src/hir_builder/expr/dispatch/calls/method/` (the method call path) and the `override` check.
**Size**: M
**Source**: `.claude/audit/reviews/LANGUAGE_REVIEW_06_PLAN_ACTIONS_2026-10-14.md` (C5)

### §982 — A class store into a nullable field leaves the source readable, a store into a non-null field moves it 🟡

Two field shapes of the same store disagree on whether the value moves. `h.n = a;` into a `Node | null` field leaves `a` readable (refcount 7 in the 2026-11-09 measurement); the same store into a `Node` field makes the next read of `a` an E0501. Where the store does not move while the other side owns the value, a release can happen twice.

MINIMAL REPRO: `class Node { x : i32 }`, `class Holder { n : Node | null }`, then `let a = new Node(); h.n = a; return a.x;`. Expected: one rule. Observed: readable. With `n : Node` (non-null): E0501. Re-measure on the binary before fixing.

MISSING FACT: the store must stamp, once, whether it moves the source, for both field shapes.

**Guard**: a `compile_pass` for the nullable field and a `compile_fail` E0501 for the non-null field, each with `EXPECTED_EXIT`; the allocation-balance sweep on both.
**Where**: `crates/2-sema/axle_sema_passes/src/hir_checks/ownership/` (the E0501 flow rules and the store move).
**Size**: M
**Source**: `.claude/audit/reviews/language-review-findings-2026-11.md` (§5, §7 item 1)

### §986 — A mutable global imported from a dependency is not refused as a constant 🟡

The same file refuses a mutable global read as a constant, but a `pub var` of a dependency crate is accepted. `HirGlobal` carries no mutability, so the check cannot see it. The prerequisite (reading a dependency's `pub const` in pass 1) holds by construction but has no multi-crate sample.

MINIMAL REPRO: crate A `pub var COUNT : i32 = 0;`; crate B `const X = A::COUNT;`. Expected: refused. Observed: accepted (re-measure).

MISSING FACT: the mutability of a global on `HirGlobal`.

**Guard**: a multi-crate `compile_fail` sample (crate A with the mutable global, crate B reading it as a constant).
**Where**: `crates/0-base/axle_hir` (`HirGlobal`), the constant check in `crates/2-sema/axle_sema_passes/src/hir_checks/`.
**Size**: S
**Source**: `.claude/audit/reviews/language-review-findings-2026-11.md` (§2, §7 item 5)

### §987 — A user function that wraps `panicMsg` is not known never to return 🟡

Only symbols of `NEVER_RETURNS` (`crates/0-base/axle_common/src/abi/runtime_fn/mod.rs:100`) count, so `fn die(m : string) { panicMsg(m); }` does not end the path: a later `x.value` after `die(...)` is refused. A user function named `exit` is refused too (E0003, reserved prelude name). The fix needs an explicit mark (an annotation or a `Never` return type, see §472).

MINIMAL REPRO: `fn die(m : string) { panicMsg(m); }` then `fn f(x : Point | null) : i32 { if (x == null) { die("no"); } return x.value; }`. Observed: refused. Expected: accepted once `die` is marked never-returning.

MISSING FACT: an explicit never-return mark on a user function, read by the flow checks.

**Guard**: a `compile_pass` with the marked wrapper; a `compile_fail` for a wrapper whose body can return.
**Where**: the flow checks of `crates/2-sema/axle_sema_passes/src/hir_checks/` (the call-never-returns test), fed by the mark.
**Size**: M
**Source**: `.claude/audit/reviews/language-review-findings-2026-11.md` (§2, §7 item 6)

### §1011 — `preserves_caller_locals` keeps the codegen caches across a scalar-argument call without proving that no global reaches a caller local 🟠

`preserves_caller_locals` answers true for a callee that does not throw and whose arguments are all scalars, so codegen keeps its load and heap-pointer caches across the call. That holds only if no frame-local handle is reachable through a global. The question was not proved, and no repro was found. A program that publishes a local's handle in a global, then calls a scalar-argument callee that writes through that global, would read a stale cache: a silent miscompile.

MINIMAL REPRO (to build, not yet written): `var g : i32[];` a global; `fn poke(n : i32) : i32 { g[0] = n; return 0; }`; `fn f() : i32 { let a : i32[] = new i32[4]; g = a; a[0] = 1; poke(2); return a[0]; }`. Expected 2 (the callee writes the caller's buffer through the global); if a stale cached load is kept, the program returns 1. Re-measure on the binary first.

MISSING FACT: a proof (or a stamp) that a local's storage is not reachable from any global once the callee is called, or the refusal of the scalar-argument rule when a global of a matching type exists.

**Guard**: a `compile_pass` with the repro above and its `EXPECTED_EXIT` (2), kept red on the current rule if the repro is confirmed; the rule narrowed or proven in the same commit.
**Where**: `crates/2-sema/axle_sema_passes/src/hir_analyses/effects/call_effects.rs` (`preserves_caller_locals`), `crates/3-codegen/axle_codegen_lowering/src/expr/calls.rs` (the cache clear).
**Size**: M
**Source**: `.claude/audit/proposals/sema-analyses/2026-11-18-callee-writes-and-schema-bundle.md` (Open questions, last item)

### §1013 — The out-of-memory policy differs by tier 🟡

The review notes that a failed allocation is handled differently per tier: the arena slow path, the heap, the huge tier and the shared allocator do not share one behaviour (abort, null, or an exception). A program therefore cannot know from its source what an allocation failure does. Not verified in depth: the review lists the sites from the code of the day.

MISSING FACT: the policy per tier, written as one rule, and the decision whether an allocation failure is a diagnostic, an abort, or a catchable error.

**Guard**: a runtime test per tier that forces the failure path (the allocator returning null) and pins the chosen behaviour.
**Where**: `crates/4-runtime/axle_runtime/src/mem/` (the arena slow path, the heap, the huge allocator, `Shared`), `crates/3-codegen/axle_codegen_lowering/src/alloc/`.
**Size**: S
**Source**: `.claude/audit/reviews/axle-surface-syntax-review-2026-11.md` (X-04)

## Found while writing a maths library (2026-12-05, Axle 0.24.0)

Reported from a maths and SIMD library (about 11 million checks at `x86-64-v2`, `v3` and `v4`). Each repro was run on 0.24.0 unless it says otherwise.

### §1016 — A field assigned from a local array that then leaves scope is left dangling 🟠

Reported by a sparse-matrix implementation (`self.rowPtr = other.rowPtr` in an `analyze` method, where `other` is a local object that dies at the end of the call): the next call to the object failed with a wrong factorisation, then `index N out of bounds`, with no diagnostic at compile time. The fix there was to copy the array element by element. A direct repro (`self.rows = o.rows` for a parameter `o`) is correctly refused by the ownership check (E0501-family "belongs to … releases it"), so the hole is on another path — a local object built inside the method, or a field of a class reached through a call chain.

MINIMAL REPRO (to build, not yet written): a sparse solver whose `analyze` keeps the arrays of a graph built by a factory (`SparseGraph::fromEdges`) reproduces it if the explicit copies are replaced by the direct field assignment.

**Guard**: a `compile_fail` (preferred: refuse the store) or a `compile_pass` with `EXPECTED_EXIT` for the minimal program, once built.
**Where**: the ownership check of a field store (`hir_checks/ownership`), field plan of `drop_insertion`; related to §862 and §982.
**Size**: M
**Source**: the sparse solvers of a maths library, 2026-12-05.

### §1017 — `x86-64-v4`: a pivot search loop yields a garbage index 🟠

`LuDecomposition32::factor`, in a maths library, searched the largest column entry inline:

```axle
var p : i64 = k;
var best : f32 = data[k * n + k].abs();
for (i of k + 1..n) {
    let v = data[i * n + k].abs();
    if (v > best) { best = v; p = i; }
}
piv[k] = p;
```

At `--target-cpu x86-64-v4` (and only there; `x86-64-v2` and `v3` are correct) `piv[0]` held a pointer-sized value (2021039814576 printed after the loop, before any use), so the later `x[p]` aborted with `index … out of bounds for length 4`. Moving the same loop into a function marked `@inline(never)` and returning `p` fixed it.

MINIMAL REPRO (to build, not yet written): remove `@inline(never)` from the pivot search above and run the LU tests at `--target-cpu x86-64-v4`.

**Guard**: a `compile_pass` with the loop and an `EXPECTED_EXIT`, run at `x86-64-v4`, once minimised.
**Where**: codegen of an index-valued select/phi in a loop vectorised or predicated for AVX-512; to be confirmed with `axle check --deep` IR.
**Size**: M
**Source**: the LU factorisation of a maths library, 2026-12-05.

### §1018 — Two files of one package that import each other cannot see each other's struct fields 🟡

`src/a.axle`: `use crate::b::B; pub struct A { pub x : f32; } pub fn aOf(b : B) : A { return A { x: b.y }; }`
`src/b.axle`: `use crate::a::A; pub struct B { pub y : f32; } pub fn bOf(a : A) : B { return B { y: a.x }; }`
`main.axle` uses both. Observed: `[E0016] Error: Field `x` not found on type `A`` at `b.axle:3:39`, although `A` is declared with `x`. A one-directional import works. Expected: a mutual import resolves, or a clear "import cycle" diagnostic.

**Guard**: a `compile_pass` (preferred) or a `compile_fail` naming the cycle.
**Where**: module and type resolution order in the package loader.
**Size**: M
**Source**: rectangular matrices (`Mat2x3` / `Mat3x2`), which are one-directional for this reason.

### §1019 — A module or directory named `f32` cannot appear in a `use` path 🟢

`use crate::f32::k::one;` → `[PARSE] Error: expected an identifier or `{` after `::` in a use path, found `f32``. Same family as §281 (a reserved word is reserved everywhere): `f32` is a type name, not a keyword in a path position. A library had to name its directory `dense/single/`. Also seen: a *file* called `f32.axle` is refused.

**Guard**: a `compile_pass` with `src/f32/k.axle`, or a `compile_fail` whose message names the reserved word and suggests a rename.
**Where**: the `use`-path parser.
**Size**: S
**Source**: the single-precision kernels of a maths library.

### §1020 — Two owned fields of a class cannot be swapped 🟢

```axle
class P { pub a : i32[]; pub b : i32[];
  P() { self.a = new i32[2]; self.b = new i32[2]; }
  pub fn swap(mut self) : void { let t = self.a; self.a = self.b; self.b = t; } }
```

→ `[E0765] `self.b` is handed to a new owner here, and `self` still owns it`. The rule is consistent, but there is no way to express a swap of two owned fields (no `std::swap`, no `own` move out of a field of `mut self`), so ping-pong buffers need an extra copy or an index. A library function `swap(mut a, mut b)` would settle it; two locals swap freely, two fields do not.

**Guard**: a `compile_pass` of a swap of two fields through whatever form is chosen.
**Where**: ownership of field moves; stdlib.
**Size**: S
**Source**: the swap tests of a maths library.

### §1030 — `handles::with` and `with_mut` are safe functions that dereference an arbitrary `i64` 🟡

`pub fn with<T, R>(handle: i64, ..)` casts the handle to `*const T` and reads it, with no `unsafe` at any call site; a stale or wrong-typed handle is undefined behaviour reachable from safe Rust. The module header rests the whole model on codegen emitting the receiver-typed symbol, and on `release` running once per sole owner (no generation word, so a double release is a double free).

MISSING FACT: either `unsafe fn` for the family (the build then names every caller) or a typed `Handle<T>` produced only by `register`; and a decision on a per-handle generation word that `with` checks.

**Guard**: the build itself for the `unsafe fn` form; a native test that a released handle is refused if a generation word is chosen.
**Where**: `crates/5-stdlib/axle_stdlib/native/handles.rs` (`with`, `with_mut`, `release`).
**Size**: M
**Source**: scout hunt of stdlib and runtime natives.

### §1031 — The `HashMap` key is drawn from the same generator user code can read and reseed 🟠

`main`'s prologue draws the two seed words (`@axle_hash_seed_lo` / `_hi`) through `__axle_stdlib_random_nextI64`, the shared xoshiro256** stream that `Random` serves. Its output reveals its state, so a program that reads later draws can roll the stream back to the prologue draws; `Random.seed` also replaces that state outright. The hash-flooding resistance of every map therefore depends on a stream the program controls. When `getrandom` fails the seed also falls back to the two clocks without any report.

MISSING FACT: a generator the program cannot reach for the hash key (a private `getrandom` draw), and a one-time report through the runtime's diagnostic writer when the entropy source refuses.

**Guard**: a native test that the key draw is independent of `seed(..)`, and a test that forces the fallback and reads a flag.
**Where**: `crates/5-stdlib/axle_stdlib/native/numeric/random.rs`, `crates/3-codegen/axle_codegen_lowering/src/builtins/hash.rs` (`emit_hash_seed_init`).
**Size**: S
**Source**: scout hunt of stdlib and runtime natives.

### §1032 — `Pattern.matches` recompiles the pattern on every call and reads a compile error as `false`; `split` joins by newline 🟡

`matches` builds `^(?:..)$` and calls `Regex::new` per call (cost, and an `Err` answers `false` without a reason). `split` returns its parts joined by `\n`, so an input piece that contains a newline is cut again by the caller.

**Guard**: a `compile_pass` calling `matches` in a loop (exit code pinned) and a native test that the anchored form is compiled once; for `split`, a sample with a newline inside a piece once an array return exists.
**Where**: `crates/5-stdlib/axle_stdlib/native/text/regex.rs`, `docs/internal/stdlib/text.md` (says a `Pattern` is compiled once).
**Size**: S
**Source**: scout hunt of stdlib and runtime natives.

### §1046 — `padStart` / `padEnd` accept a pad target no ceiling refuses 🟢

`"x".padStart(2147483647, 48)` asks for a result of `padCount * 4` bytes and gets it: about 8 GiB are requested with no refusal that names the pad, and a machine that cannot supply them reports a plain out-of-memory. The count is exact (computed in `i64`); what is missing is a ceiling shared with the string payload bound, and a typed refusal above it, so that an oversized pad reads as a length error and not as an exhausted machine (the same split `§1047` asks of the allocator door).

**Repro**: `"x".padStart(2147483647, 48)`.
**Guard**: a `compile_pass` sample expecting the refusal for a target above the ceiling; red before the fix.
**Where**: `crates/5-stdlib/axle_stdlib/axle/text/text.axle` (`__stringPadStart`, `__stringPadEnd`).
**Size**: S
**Source**: scout hunt of stdlib and runtime natives.

### §1047 — A string above the payload bound is reported as out of memory 🟢

`alloc_string_uninit` returns null both when `len` exceeds `STRING_MAX_PAYLOAD_BYTES` and when the recycler fails, and `AxleString::build` raises `ILLEGAL_STATE` with the out-of-memory text for either. A concat or a repeat that is merely too long reads as an exhausted machine.

MISSING FACT: the two refusals told apart at the allocator door (a typed result, not a null) and one message per cause.

**Repro**: `"ab".repeat(n)` whose result exceeds `STRING_MAX_PAYLOAD_BYTES`; the raised message is the out-of-memory text.
**Guard**: a runtime test that builds `STRING_MAX_PAYLOAD_BYTES + 1` and asserts the message is not the out-of-memory one; red before the fix.
**Where**: `crates/4-runtime/axle_runtime/src/ffi/marshal/mod.rs` (`alloc_string_uninit`, `AxleString::build`), `crates/5-stdlib/axle_stdlib/native/text/text.rs` (`__string_concat`, `__stringRepeat`).
**Size**: S
**Source**: scout hunt of stdlib and runtime natives.

### §1048 — `Socket.read(0)` is read as one byte where the stream read refuses it 🟢

`Socket.read` clamps `max` with `max.clamp(1, SOCKET_READ_MAX_BYTES)`, so `max <= 0` becomes a one-byte read; the synchronous stream read refuses the same request with `INVALID_READ_REQUEST_MESSAGE`. Two doors for one request answer differently. `isReachable` (`dns.rs`) turns a zero or negative timeout into `Duration::ZERO` and answers `false` without trying, which the surface does not say.

> **To reconfirm:** that the `.axle` doc of `Socket.read` promises no coercion, and that `isReachable` documents the zero timeout.

**Guard**: a sample calling both reads with `max = 0` expecting the same refusal; red before the fix.
**Where**: `crates/5-stdlib/axle_stdlib/native/net/socket_wait.rs`, `crates/5-stdlib/axle_stdlib/native/net/stream.rs`, `crates/5-stdlib/axle_stdlib/native/net/dns.rs`.
**Size**: S
**Source**: scout hunt of stdlib and runtime natives.

### §1049 — `System.getProperty` cannot tell an unset key from an empty value 🟢

An unknown key answers `""`, the same as a property set to the empty string. The `.axle` doc states it, so this is a surface decision, not a defect of the code: a nullable result or a `hasProperty` companion would carry the difference. A surface change moves the declaration, `docs/public/` and the CHANGELOG together.

**Guard**: a sample setting a key to `""` and reading an unset key, asserting the two answers differ once the surface exists.
**Where**: `crates/5-stdlib/axle_stdlib/native/sys/sys.rs`, `crates/5-stdlib/axle_stdlib/axle/sys/sys.axle`.
**Size**: S
**Source**: scout hunt of stdlib and runtime natives.

### §1050 — Every `Random` instance is the one process-wide stream, and `seed` reseeds them all 🟡

`Random_seed` reseeds the process-wide stream, so `new Random(42)` followed by `new Random(7).seed(1)` changes the first instance's sequence. The `.axle` doc says the class has no per-instance state, but the class name and a `seed` method on the instance promise it.

MISSING FACT: either per-instance state (a handle through `native/handles.rs`, or an Axle class over `u64` fields once §592 settles the shared stream), or the instance `seed` removed so the surface says what it is.

**Guard**: a `compile_pass` sample creating two instances and seeding one, asserting the other's draws do not move; red before the fix.
**Where**: `crates/5-stdlib/axle_stdlib/native/numeric/random.rs`, `crates/5-stdlib/axle_stdlib/axle/numeric/random.axle`.
**Size**: M
**Source**: scout hunt of stdlib and runtime natives.

### §1051 — `stringFromBytesRaw` hands an interior NUL to `AxleString::build`, whose contract says NUL-free 🟢

`AxleString::build` documents that the caller guarantees NUL-free UTF-8; `__axle_stdlib_text_stringFromBytesRaw` passes interior NUL bytes through by design. A C view of such a string stops at the NUL, so `printString` of `"a\0b"` may show `a`. One contract has to give: `build` allows NUL for a length-headed string, or the raw door refuses it.

> **To reconfirm:** what `printString` shows for `"a\0b"` before the guard is written.

**Guard**: a sample building a string with an interior NUL and printing it, with the chosen contract pinned.
**Where**: `crates/4-runtime/axle_runtime/src/ffi/marshal/mod.rs` (`AxleString::build`), `crates/5-stdlib/axle_stdlib/native/text/text.rs` (`__axle_stdlib_text_stringFromBytesRaw`).
**Size**: S
**Source**: scout hunt of stdlib and runtime natives.

### §1055 — The runtime's panic containment does not run in the shipped archives 🟠

`catch_unwind` in `concurrency/thread/os_thread.rs`, `concurrency/coro/offload/pool.rs` and `concurrency/coro/scheduler/capture.rs` is dead in archives built with `-Cpanic=immediate-abort`: a Rust panic inside a native called from a `Thread` body aborts the process instead of surfacing as a `Panicked` result. The docs now say so; the behaviour is the open part. Either the containment is real (a different panic strategy for the archives) or the three sites and their fallbacks are deleted, which is also the set §757 must move.

> **Repro:** build the archives with `tools/scripts/build-libs.sh`, run a native that panics under a `Thread` body.

**Guard**: a watchdog asserting the panic strategy the docs name for the shipped archives; red when they differ.
**Where**: `crates/4-runtime/axle_runtime/src/concurrency/thread/os_thread.rs`, `concurrency/coro/offload/pool.rs`, `concurrency/coro/scheduler/capture.rs`, `tools/scripts/build-libs.sh`, `docs/internal/concurrency/io-reactor.md`
**Size**: M
**Source**: scout hunt of stdlib and runtime natives, third pass.

### §1056 — Runtime doors that hide a refusal or trust a pointer 🟡

- The offload pool aborts through `abort_with_diag` when the OS refuses every worker (`Pool::start`), where `Thread.run` raises. Repro: lower `RLIMIT_NPROC` to the process count, then an offloaded await.
- `axle_join_results`, `axle_join_finish`, `axle_join_step` and `axle_join_count` (`coro/join.rs`) dereference the join pointer with no null refusal, and `axle_join_begin` takes `count.max(0)` into an unbounded `Vec::with_capacity`. Codegen always passes a live box, so a codegen bug becomes undefined behaviour instead of a refusal.
- `axle_arena_reset_to_mark` returns silently on a mark whose cursor exceeds `CHUNK_SIZE` and clamps over-large chunk and big targets: a forged mark is hidden, not refused.
- Exception registry: a non-UTF-8 name is dropped silently in both doors, and a native class never registered prints one stderr line per throw regardless of `AXLE_VERBOSE`. `throw_native_str` keeps an interior NUL while the clip lives one call up in `raise`, and `snapshot_if_native` reads through `CStr`: two doors for one boundary.
- `axle_panic_msg` marks a message of exactly `MAX_LEN` bytes "(truncated)" even when the NUL follows.

**Guard**: a test per door: a refusing spawn hook asserts `IllegalStateException`; null-refusal tests on the four join entry points; `test_reset_to_mark_rejects_out_of_range_cursor` asserts a diagnostic; a `throw_native_str` test with an interior NUL; a boundary-length `axle_panic_msg` test; each red before its fix.
**Where**: `crates/4-runtime/axle_runtime/src/concurrency/coro/offload/pool.rs`, `concurrency/coro/join.rs`, `mem/arena/mod.rs`, `exception/registry.rs`, `exception/native_throw.rs`, `diag.rs`
**Size**: M
**Source**: scout hunt of stdlib and runtime natives, third pass.

### §1057 — The stats shims count before the allocation succeeds, and the profile hooks are unproven under the tracker 🟡

- `__axle_stats_malloc`, `__axle_stats_calloc` and `__axle_stats_realloc` call `note_alloc` before the libc call, so a failed allocation counts an allocation that is never tracked; `__axle_stats_realloc` calls `track_free` before `libc::realloc`, so a null result leaves a tombstone and the later real free reads as a double free.
- `profile/registry.rs` `snapshot()` pops the open frames of live threads at exit, so a worker still running loses its time and later attaches to the root. `NodeId(len as u32)` and `FunctionId::from_hook_argument(i64 as u32)` wrap silently at the limit (unreachable in memory terms).

> **To reconfirm:** profile hooks' `note_alloc` locks the tree under the alloc tracker (`outside_shim` guards only the tracker), and `alloc_track.rs` and `alloc_stats.rs` disagree on whether Rust-internal allocations are redirected. Verify with a `--profile` build of a deep call tree. Also unverified: `%f` through `Display` in `ffi/printf.rs` prints the shortest representation, not fixed precision; check against `docs/public/`.

**Guard**: a shim test with a failing allocator (red before the fix); a profile sample with a worker alive at exit; boundary tests refusing through `try_from`.
**Where**: `crates/4-runtime/axle_runtime/src/mem/stats/`, `crates/4-runtime/axle_runtime/src/profile/`, `crates/4-runtime/axle_runtime/src/ffi/printf.rs`
**Size**: M
**Source**: scout hunt of stdlib and runtime natives, third pass.

### §1058 — `axle_tls` and the reactor: deadlines and re-arms that do not do what the surface says 🟡

- TLS connect applies its timeout per resolved address and DNS has no deadline, while `tls.axle` says it bounds the connect.
- `__axle_tls_close` locks the stream mutex before shutdown, so a close behind a blocked read waits for the read; a `try_clone` kept for close-notify would not.
- `TlsStream::write` now reports the taken count after a flush failure; no network-free test exists (a loopback TLS server fixture is missing).
- Reactor `add` of the same key and descriptor with another direction answers `Added` and drops the new direction (first wins, undocumented at the call site); `rearm` and `disarm_key` discard a failed `modify` (`queue.rs`), so the descriptor keeps a wider kernel interest than its set (verify the caller settles through `forget_dropped`); `wait` sizes its event buffer from the first call's `out.len()` for the thread's life.

**Guard**: a connect test against a blackholed address with several records; a close-during-read test; the loopback fixture for the partial write.
**Where**: `crates/5-stdlib/axle_tls/src/stream.rs`, `crates/5-stdlib/axle_tls/src/handles.rs`, `crates/4-runtime/axle_reactor/src/waiters.rs`, `crates/4-runtime/axle_reactor/src/queue.rs`
**Size**: M
**Source**: scout hunt of stdlib and runtime natives, third pass.

### §1059 — `std::io`: a NUL cuts a written line, a read error reads as end of input, a pipe has no size 🟡

- `BufferedWriter` and `PrintWriter` `write`, `writeLine`, `print` and `println` go through `fs::fputs`: a string with an interior NUL is cut at it and the return is unchecked. Repro: copy a `"a\0b"` line from a `BufferedReader` to a `BufferedWriter`; one byte survives. Blocked on a `string` to pointer decay for `fwrite` (§1066).
- `BufferedReader.__refill` reads an `fread` error as end of input, so `readLine` returns the partial line as complete.
- `FileInputStream.skip`, `available` and `Path.size` on a pipe see `ftell == -1`: `available` now answers 0, `Path.size` still clamps to 0 silently.
- `Path.isAbsolute("C:foo")` answers true and `path_separators_windows.axle` pins it (return 6); a drive-relative path is not absolute, so decide, then change the sample and the code together. `Path.extension("a.")` answers `"."` where Rust answers empty; decide, then table `a.`, `.bashrc`, `a.b.c`.
- `Path.readText` says "byte-exact" but goes through the total bridge (invalid UTF-8 becomes U+FFFD, NUL is carried), the same gap as `ByteArrayOutputStream.toString` against the `bytesToString` doc.

**Guard**: round-trip sample of `a\0b` (three bytes); a read from a directory handle; a pipe sample; a file with the byte `0xFF` and one with `0x00` through `readText`.
**Where**: `crates/5-stdlib/axle_stdlib/axle/io/`, `tests/samples/compile_pass/stdlib/io/path_separators_windows.axle`
**Size**: M
**Source**: scout hunt of stdlib and runtime natives, third pass.

### §1060 — `std::text`: quoting, JSON numbers, version, offsets and base64 strictness answer against their docs 🟡

- `Json.int("1e3")` returns 1 against a doc saying the exponent is truncated; `Json.num("1e400")` answers 0.0 because `parseF64` refuses a non-finite value: refuse, or answer the IEEE infinity.
- `version` accepts `"1.0.0+"` (empty build metadata) though its header says strict.
- `Matcher.start()` and `end()` are byte offsets on a character-indexed string surface: verify the unit of `substring`, then add `byteStart` / `byteEnd` or convert.
- base64 decode accepts non-zero unused low bits (`"QR=="` equals `"QQ=="`); decide strict.
- `parseI32Base` and `parseI64Base` do not trim, the native `parseI32` and `parseI64` do.
- `csvFieldCount` and `csvField` run two copies of the quote state machine: one scanner.

**Guard**: one sample per line above, written to fail on the present answer.
**Where**: `crates/5-stdlib/axle_stdlib/axle/text/`, `crates/5-stdlib/axle_stdlib/native/text/`
**Size**: M
**Source**: scout hunt of stdlib and runtime natives, third pass.

### §1061 — `std::sys`: a long argument reads as empty, a long path reads as empty, `Process` loses its child 🟡

- An argv token longer than `ARG_BYTES` reads `""` (`__argAt`), so `argParseFlag` misses it and `argFirstPositional` counts an overlong option as the first positional. Refuse, or grow as `getEnv` does.
- `cwd()` folds `PATH_TOO_LONG` and `PATH_DOES_NOT_FIT` into `""`; `getEnv` past `ENV_VALUE_MAX_BYTES` returns `""` while `hasEnv` is true, against the "never cut" header. A typed refusal changes the surface.
- `pageSize()` is the constant 4096, wrong on Apple Silicon, and `sys.md` says 4 KiB: a `sysconf` binding with a per-target selector.
- `copyFromString(dst, src, n)` is public with an unbounded `n`; make it private to `std::core::bytes` or add a checked door.
- `Process.close()` declares `! IOException` and only calls `destroy()`, which throws nothing; scope exit kills a live child (a design question).
- `ProcessBuilder` setters on a dead handle are silent no-ops (`edit_builder` discards the answer of `with_mut`), and `ProcessBuilder_start` spawns while holding the builder lock.
- `Process.waitFor` loses the child and its captured output when `offload_or` answers the fallback (a worker panic): the child is taken out of the state first and never put back.
- `spawn_gate` (`sys_windows.rs`) uses `std` `OnceLock` and `Mutex` where the runtime's const-constructible `Mutex` would do; needs an `nm` check of the staticlib first.

**Guard**: a sample per line (overlong argument, overlong path, `waitFor` after a failed offload); a test of the typed refusals once the surface is chosen.
**Where**: `crates/5-stdlib/axle_stdlib/axle/sys/`, `crates/5-stdlib/axle_stdlib/native/sys/`
**Size**: M
**Source**: scout hunt of stdlib and runtime natives, third pass.

### §1062 — `std::time` and `std::net`: a recursion on `i64::MIN`, probes that multiply a deadline, closes that declare what they never raise 🟡

- `__dtPad(i64::MIN, w)` recurses forever (`-v` wraps); latent, callers pass days and years. `parseIso8601` carries out-of-range components by design (stated in `time.md`): decide whether to refuse.
- `isReachable` probes ports 7, 80 and 443, each with the full deadline and its own resolve (up to three times the deadline); the same for the `dns` form.
- A resolver worker that dies before sending is reported as `TimedOut`: `OneshotReceiver::recv_timeout` answers `None` for both, so the runtime has to tell an abandoned sender from a late one.
- `Socket.close`, `ServerSocket.close` and the stream closes declare `IOException` and never raise; the shutdown error is discarded.
- `streamReadInto` clamps `max` to a constant, not to the caller's buffer length, against its own comment; the array has to be passed across.
- `ReentrantLock.lock` and `ReadWriteLock.readLock` / `writeLock` on a null or closed handle return with no hold, and the surface declares no throw: it needs `! IllegalStateException`, a surface change.
- `native/net/sys` platform pairs (`resolve.rs`, unix and windows) duplicate `service_of`, `collect` and `lookup_reason` line for line.

**Guard**: `__dtPad(i64::MIN, w)` unit test; a timing test that `isReachable` keeps one deadline; a sample per refusal once the surface exists.
**Where**: `crates/5-stdlib/axle_stdlib/axle/time/`, `crates/5-stdlib/axle_stdlib/native/net/`, `crates/5-stdlib/axle_stdlib/native/concurrent/`
**Size**: M
**Source**: scout hunt of stdlib and runtime natives, third pass.

### §1063 — The stdlib build script checks less than it claims, and folds an enum discriminant with a wrapping shift 🟡

- `#[axle_native]` duplicate-shim detection covers one file; a generic class shim is checked only at the `i32` mono-dimension (`native_scan.rs` `validate_coherence_source`), so a missing `u32` or `i64` shim surfaces at the user's link line.
- `collect_files` in `fingerprint.rs` treats a symlink to a directory as a file, `fs::read` fails and the drift check answers `Unavailable`: follow it (cycle risk) or refuse. `handle.join().ok()?` turns a panicking reader thread into `Unavailable`; non-UTF-8 names hash by lossy spelling; the framing bytes are unescaped.
- `eval_enum_discriminant` (`build.rs`) and `axle_sema` `enum_.rs` `apply_bin` share the `checked_shl` flaw: `2 << 127` folds to 0. Fix both together, as one exhaustive `pub` fn in `axle_sema`, with a `compile_fail` sample.
- `ast_type_to_shallow_ref` uses the `<unmodeled>` sentinel and a wildcard arm; several build panics stand where `issues` belongs (`build.rs`, `metadata.rs`, `generic_body_refs.rs`, `wait_export.rs`); `runtime_metadata` panics inside a `OnceLock`; coherence issues are pushed in `HashMap` order.
- `axle_stdlib_drift` includes `build_modules/fingerprint.rs` by `#[path]`, so moving `build_modules` breaks it with a path error.
- `STDLIB_SOURCE_DIR` embeds the build machine's absolute path in every binary (see the docs drift entry).

**Guard**: a native-scan test with a duplicate shim in two files and a missing `u32` shim; a fingerprint test over a symlinked directory; `compile_fail` for `2 << 127`.
**Where**: `crates/5-stdlib/axle_stdlib/build.rs`, `crates/5-stdlib/axle_stdlib/build_modules/`, `crates/2-sema/axle_sema/src/`, `crates/5-stdlib/axle_stdlib/src/lib.rs`
**Size**: M
**Source**: scout hunt of stdlib and runtime natives, third pass.

### §1072 — A `void` call is accepted as a call argument and as the arm of a value `match` 🟠

```axle
fn touch() : void {}
fn takes(x : i32) : i32 { return x; }
fn main() : i32 { return takes(touch()); }   // sema accepts; codegen: "call arguments do not match the callee"
```

The assignability door absorbs a `void` source for the `CallArgument` and `MatchArm` contexts (`assignability/rules.rs`, `unit_verdict`), so a `void` value reaches codegen as an argument or types a value `match` from its other arm. The same root as §853 (a `void` parameter). A `void` value in a return, an index, an array count, a dereference, a negation and a `releaseSlot` index is refused already.

**What blocks**: the stdlib runtime sources type some exception names as `Unit` when the exception policy degrades (`UnknownExceptionPolicy::Degrade`), so the absorb may be load-bearing; `Degrade` first has to yield an error-typed placeholder, then the absorb goes.
**Repro**: the program above; for the arm, `let x : i32 = match (n) { 1 => touch(), _ => 2 };`.
**Guard**: `compile_fail` `functions/void_call_as_an_argument.axle` and a value `match` with a `void` arm; a `compile_pass` statement `match` whose arms are all `void`.
**Where**: `crates/2-sema/axle_sema_core/src/assignability/rules.rs`, `hir_builder/expr/ctrl/match_expr/mod.rs`.
**Size**: M

### §1073 — A `catch` of a pointer-like non-class type is accepted silently 🟡

```axle
exception E {}
fn main() : i32 { try { } catch e : Shared<E> { } return 0; }   // compiles
```

`type_is_throwable` answers true for a type it cannot classify, so `Shared<E>` binds a catch clause that no raise can reach. Observed on the release binary.

**Guard**: a `compile_fail` `catch_pointer_like_type.axle` expecting E0001 (or the dedicated code §1009 settles).
**Where**: `crates/2-sema/axle_sema_passes/src/hir_checks/exceptions/`.
**Size**: S

## Security review of the tree (2026-12-07)

### §1079 — isLoopback answers false for loopback spellings the connection resolves 🟢

`isLoopback` (`crates/5-stdlib/axle_stdlib/axle/net/dns.axle:328`) accepts: the name `localhost` compared case-insensitively over exactly nine bytes (`__isLocalhostName`, line 283), a strict dotted quad whose first octet is 127, and an IPv6 address equal to `::1`. Read against that code:

- `127.1`, `2130706433`, `0x7f.0.0.1`: `__ipv4SpanValue` (line 96) requires exactly four decimal octets with no leading zero, so these are not recognised, yet the system resolver may treat them as loopback.
- `0.0.0.0`: parses, first octet 0, answers false.
- `::ffff:127.0.0.1`: the IPv6 branch requires groups 0-6 to be zero and group 7 equal to 1, so a v4-mapped address answers false.
- `localhost.`: length differs from nine, answers false.

**Guard**: Table test of the spellings above (red for each before) and a `urlPort("http://h:abc/")` case that is not confused with "no port".
**Where**: `crates/5-stdlib/axle_stdlib/axle/net/dns.axle`
**Size**: S
**Source**: security review of the tree at `c5038b5`, read and not run.

### §1081 — A TLS close without close-notify is read as a normal end of an EOF-delimited HTTP body 🟢

`TlsStream::read` (`crates/5-stdlib/axle_tls/src/stream.rs:108`) maps the `UnexpectedEof` that rustls raises for a peer that closed without a close-notify alert to `Ok(0)`, the same answer as a clean end of stream. The doc on the function states that this is deliberate: "HTTP/1.1 framing by EOF depends on reading that case, and most servers on the web close that way".

`readEofBody` (`crates/5-stdlib/axle_stdlib/axle/net/httpbody.axle:116`) reads until a read returns 0 or less and then accepts the body. A response delimited by connection close (no `Content-Length`, no chunking) can therefore be cut short by someone on the network path who injects a TCP close, and the client returns it as complete.

Bodies with a declared length are protected: the length reader throws "connection closed before the declared HTTP body arrived" (`httpbody.axle:90`). Chunked bodies are said to be protected too; the chunked reader was not read here.

**Guard**: A TLS loopback fixture that closes without close-notify mid-body of an EOF-delimited response: the client raises. The tracker already notes that no loopback TLS server fixture exists.
**Where**: `crates/5-stdlib/axle_tls/src/stream.rs`, `crates/5-stdlib/axle_stdlib/axle/net/httpbody.axle`
**Size**: S
**Source**: security review of the tree at `c5038b5`, read and not run.

### §1082 — The HTTP client has no default timeout, and a timeout bounds each read, not the exchange 🟢

`HttpClient::new` sets `timeout = 0` (`crates/5-stdlib/axle_stdlib/axle/net/http.axle:66`), and the value is passed to every exchange. A zero timeout means no deadline, so a server that accepts the connection and never answers holds the caller for as long as the socket lives.

When a timeout is set, the TLS layer applies it as the socket read and write timeout (`crates/5-stdlib/axle_tls/src/stream.rs:88-95`), that is, per operation. A server that sends one byte just before each expiry can keep the exchange open indefinitely.

**Guard**: A loopback server that accepts and stays silent: the call fails after the default; a server that sends a byte per interval shorter than the read timeout: the call fails at the overall deadline. Red before.
**Where**: `crates/5-stdlib/axle_stdlib/axle/net/http.axle`, `crates/5-stdlib/axle_tls/src/stream.rs`
**Size**: M
**Source**: security review of the tree at `c5038b5`, read and not run.

### §1085 — A completed IO future that is cancelled never releases its result 🟡

`capture_done` (`crates/4-runtime/axle_runtime/src/concurrency/coro/scheduler/capture.rs:72`) builds every IO and offload-poll completion with `result_drop: ResultDrop::None`; its own comment says the classification rides `axle_coro_create`, the coroutine path only. `axle_coro_cancel` (`concurrency/coro/consume.rs:184`) releases a `Done` entry's result through `result_drop.release(result)`, which is a no-op for `None`.

Two IO operations hand out an owned value through that path (`crates/5-stdlib/axle_stdlib/native/net/socket_wait.rs`, `server_socket.rs`): `ParkedText` returns an owned `AxleString` (`into_raw_i64`), and `ParkedAccept` returns a handle registered with `handles::register_locked`, which owns the accepted socket. When such a future has settled `Done` and is then cancelled instead of awaited, the string or the socket descriptor is never released.

**Guard**: A runtime test that registers an `IoPollable` completing with an owned string, lets it settle, cancels it, and asserts one release (red today); and an integration sample that runs N expired `Async::all([...]).timeout(ms)` over a socket pair and compares open descriptors before and after.
**Where**: `crates/4-runtime/axle_runtime/src/concurrency/coro/scheduler/capture.rs`, `concurrency/coro/consume.rs`, `crates/5-stdlib/axle_stdlib/native/net/socket_wait.rs`, `concurrency/coro/join.rs`
**Size**: M
**Source**: security review of the tree at `c5038b5`, read and not run.

### §1087 — The offload pool queue is unbounded and cancelling a future leaves its job queued 🟢

`Pool::enqueue` (`crates/4-runtime/axle_runtime/src/concurrency/coro/offload/pool.rs:198`) pushes onto `q.jobs`, a `VecDeque`, with no limit. The pool grows workers only up to `OFFLOAD_POOL_MAX` (256, line 39); past that, jobs wait in the queue. Cancelling the future that submitted a job does not remove or flag the queued job: it still runs, and `OffloadSlot` releases its outcome afterwards.

A burst of slow jobs (for example name resolutions that block on the resolver) behind a saturated pool makes the queue, and the memory it holds, grow with the number of submissions.

Same queue as §139, a different symptom: here the queue grows.

**Guard**: A runtime test that saturates the pool with blocked jobs, submits more than the bound, and asserts the refusal; and a test that cancels a queued job and asserts it never runs.
**Where**: `crates/4-runtime/axle_runtime/src/concurrency/coro/offload/pool.rs`
**Size**: M
**Source**: security review of the tree at `c5038b5`, read and not run.

### §1103 — A redirect's absolute Location is read after the response that owned it is released 🟠

`runExchange` (`crates/5-stdlib/axle_stdlib/axle/net/httpcall.axle`) takes `response.header("Location")`, resolves it, and stores the answer in `url` for the next hop while `response` is released at the end of the iteration. For a relative reference `resolveLocation` builds a new string; for an absolute one it returned its argument, a view into the released response, so the next `exchange` read freed memory (`unsupported URL scheme: AxleString`, or a crash). The loop now copies the absolute case, which closes this site; the mechanism is general: a borrowed getter result that survives its owner is not refused anywhere in sema.

**Repro**: `HttpClient().get` against a server that answers `302` with `Location: http://127.0.0.1:<other port>/x`, built without the copy in `resolveLocation`.
**Guard**: a sema check that a value derived from a `string` getter of a local is not stored in an outer-scope local that outlives that local; `http_loopback_redirect_policy` holds the site.
**Where**: `crates/5-stdlib/axle_stdlib/axle/net/httpcall.axle`, `crates/2-sema/axle_sema_passes/src/hir_checks/`
**Size**: M
**Source**: found while testing the cross-origin redirect change.

### §1131 — A trait bound on a generic free function does not make the trait's methods callable 🟠

`fn total<T : Sized>(x : T) : i32 { return x.size(); }` is refused with E0015 ("Method `size` not found on type `T0`"), even when the argument's class declares `: Sized`. The same bound on a generic **class** (`class Holder<T : Sized>`) is accepted and its methods dispatch, as `docs/internal/language/traits-and-generics.md` describes. The message also names the internal placeholder `T0` instead of `T`.

**Repro**: `trait Sized { fn size(self) : i32; }`, `class Bag : Sized { … pub fn size(self) : i32 }`, `fn total<T : Sized>(x : T) : i32 { return x.size(); }`, `total(new Bag(4))`; `axle check` prints E0015.
**Guard**: a `compile_pass` sample calling the bound's method through `x : T` in a free function, plus a `compile_fail` one for a method the bound does not name that spells `T`.
**Where**: `crates/2-sema/axle_sema_lowering/src/hir_builder/expr/dispatch/calls/`, `crates/2-sema/axle_sema_lowering/src/hir_builder/stdlib_class/instantiate/bounds.rs`
**Size**: M
**Source**: found while checking how a trait bound reaches a method.

### §1136 — `await spawn f(x).timeout(ms)` is refused with E0015 on the task's result type, not on the precedence that caused it 🟡

`spawn` takes a whole postfix expression, so `spawn f(x).timeout(ms)` spawns `f(x).timeout(ms)`: `.timeout` is looked up on `f`'s `i32` result. The program is wrong, but the two diagnostics (E0001 "initializer is `void`", E0015 "Method `timeout` not found on type `i32`") never say that the deadline was attached to the call inside the task instead of its handle. Naming the handle first (`let t = spawn f(x); await t.timeout(ms)`) or `(spawn f(x)).timeout(ms)` under `await` compiles.

**Repro**: `fn work(x : i32) : i32 { return x; }`, `let v : i32 = await spawn work(1).timeout(50);`; `axle check` prints E0001 and E0015.
**Guard**: a `compile_fail` sample whose expected diagnostic carries a hint naming the parenthesised handle.
**Where**: `crates/2-sema/axle_sema_lowering/src/hir_builder/expr/dispatch/concurrency.rs` (the spawn operand), `crates/2-sema/axle_sema_lowering/src/hir_builder/expr/dispatch/calls/intrinsics/task_methods.rs`
**Size**: S
**Source**: found while writing the target program of the colorless concurrency work.

## Requested by a server program

### §1153 — `@float(strict)` is lost when a small function is inlined into a caller of another mode 🟡

The mode lives on the function (`HirFunction::fp_mode`) and codegen reads the mode of the function it is emitting (`current_fp_mode`). `inline_trivial` splices the callee's expression into the caller and compares no mode, so a strict body emitted inside a default caller carries `contract`. The annotation then promises something the binary does not hold, with no diagnostic. The same reading makes a strict body `fast` inside a `@float(fast)` caller.

**Repro**:

```axle
@float(strict) fn s(a : f64, b : f64, c : f64) : f64 { return a * b + c; }
fn main() : void {
    let xs = new f64[3]; xs[0] = 0.1; xs[1] = 10.0;
    let a = xs[0]; let b = xs[1]; let c = xs[2];
    println(s(a, b, c));
}
```

`axle build x.axle -O0 --emit llvm-raw` keeps `@s` with a plain `fmul double` / `fadd double`. At `-O1` and `-O3` the call is gone and the arithmetic in `@main` is `fmul contract` / `fadd contract`. With `@float(fast)` on `main`, it is `fmul fast` / `fadd fast`. The locals matter: `s(xs[0], xs[1], xs[2])` is not spliced and stays strict.

> **To reconfirm:** a wrong *value*. Loops compared against a strict reference at `-O1`, `-O3`, `-O3 +fma` and `-O3 --target-cpu=x86-64-v3` gave 0 differences, and the assembly held no fused instruction. What is proved is the lost guarantee, not a miscompiled result.

**What blocks**: choose between refusing the splice when the modes differ (small, loses the inlining of strict leaves) and carrying the mode on the expression. LLVM's own inliner does not have the problem: it moves instructions with their flags. The other passes that move an expression between functions (`ctor_inline`, `factory_inline`) are to be read for the same gap.
**Guard**: an IR test at `-O1`: the operations of a strict callee inlined into a default caller carry no `contract`, and into a `@float(fast)` caller no `reassoc`. Red today.
**Where**: `crates/2-sema/axle_sema_passes/src/hir_passes/dispatch/inline_trivial/mod.rs` (`trivial_body_table`, `try_inline_call`), `crates/3-codegen/axle_codegen_lowering/src/ctx/resolve.rs` (`current_fp_mode`).
**Docs**: `docs/internal/codegen/optimization/metadata.md`.
**Size**: S
**Source**: requested by a server program, axle 0.25.0, 2026-12-22.

### §1165 — `1 << n` in an `i64` context shifts 32 bits: the constant form is right, the variable form is silently wrong 🟠

A shift does not join its operands (`tour.md` says so), so the result has the type of the left one. An untyped literal there becomes `i32` even when the expected type is `i64`, and the count is taken modulo 32. Nothing is reported.

**Repro**:

```axle
fn main() : i32 {
    let n : i64 = 40;
    let a : i64 = 1 << 40;   // 1099511627776
    let b : i64 = 1 + n;     // 41
    let c : i64 = 1 << n;    // 256, expected 1099511627776
    println("${a} ${b} ${c}");
    return 0;
}
```

Seen at `-O0` and `-O3`. It bit a real port: setting bit 52 of a double's mantissa gave `1048576`. Workaround: `let one : i64 = 1; one << n`.

**What blocks**: choose between giving the literal the expected type, which makes the two forms agree, and refusing or warning when an `i32` shift is widened by its context.
**Guard**: the sample above, `a` and `c` equal, at `-O0` and `-O3`.
**Where**: `crates/2-sema/axle_sema_lowering/src/hir_builder/expr/binary/bit.rs` (the result type of a shift is `lhs.ty`).
**Docs**: `docs/public/language/tour.md`, the paragraph on mixed signs.
**Size**: S
**Source**: requested by a server program, axle 0.25.0, 2026-12-22.

### §1166 — A generic class built inside a generic `Thread::run` entry fails LLVM verification 🟠

`axle build -O 1` accepts the program and stops at the end: "Global is external, but doesn't have external or weak linkage! ptr @"Worker::__ctor"", then the same for `Worker.serve`. Read from the message, not from the compiler: the instances of the class seem to be declared and never emitted.

**Repro**:

```axle
use std::concurrent::Thread;
use std::lang::IllegalStateException;
trait Kern { fn go(mut self, i : i32) : void; }
class Sq : Kern { pub n : i32 = 0; pub fn go(mut self, i : i32) : void { self.n = self.n + i; } drop() { println("drop kernel"); } }
class Worker<K : Kern> {
    kernel : Shared<K>;
    Worker(kernel : Shared<K>) { self.kernel = kernel; }
    fn call(mut self, mut k : K, i : i32) : void { k.go(i); }
    pub fn serve(mut self, i : i32) : void { var s : Shared<K> = self.kernel; self.call(mut s, i); }
}
fn body<K : Kern>(k : K, i : i32) : void { var w : Worker<K> = new Worker<K>(k); w.serve(i); }
class Pool<K : Kern> {
    pub fn start(self, k : Shared<K>) : void {
        try { let t : Thread = Thread::run(body, k, 4); t.join(); } catch e : IllegalStateException { }
    }
}
fn main() : i32 {
    let k : Shared<Sq> = share new Sq();
    var p : Pool<Sq> = new Pool<Sq>();
    p.start(k);
    return k.n;
}
```

**Cost to a program**: no generic worker pool on persistent OS threads. A job library spawns tasks for each loop instead.
**Guard**: the program above builds and returns 4.
**Size**: to be measured.
**Source**: requested by a server program, axle 0.25.0, 2026-12-22.

### §1167 — `ArrayList<Shared<Slot<K>>>` in a generic method, with a `spawn` on its elements, breaks codegen (`store_at`) 🟡

`axle build -O 1` stops with "IR-assembly invariant violated: store_at: the value is not what the address holds (the address holds %"T.Slot<Sq*>", the value is ptr)". Not reduced further: whether the list, the `spawn` or both are needed is not established.

**Repro**:

```axle
use std::concurrent::{AtomicI64};
trait Kern { fn go(mut self, i : i32) : void; }
class Table { pub v : i32 = 1; }
class Sq : Kern { pub n : AtomicI64; table : Shared<Table>;
    Sq() { self.n = new AtomicI64(0); self.table = share new Table(); }
    pub fn go(mut self, i : i32) : void { for (r of 0..30000000) { let t : Shared<Table> = self.table; self.n.addAndGet((t.v) as i64); } }
    drop() { println("drop kernel"); } }
class Slot<K : Kern> {
    kernel : Shared<K>;
    index : i32;
    Slot(kernel : Shared<K>, index : i32) { self.kernel = kernel; self.index = index; }
    fn call(mut self, mut k : K) : void { k.go(self.index); }
    pub fn serve(mut self) : void { var s : Shared<K> = self.kernel; self.call(mut s); }
}
class Pool<K : Kern> {
    pub fn run(mut self, kernel : Shared<K>) : void {
        var slots : ArrayList<Shared<Slot<K>>> = new ArrayList<Shared<Slot<K>>>();
        let fs : Future<void>[] = new Future<void>[4];
        for (i of 0..4) {
            let s : Shared<Slot<K>> = share new Slot<K>(kernel, i);
            var t : Shared<Slot<K>> = s;
            slots.add(s);
            fs[i] = spawn t.serve();
        }
        for (i of 0..4) { await fs[i]; }
    }
}
use std::collections::ArrayList;
fn main() : i32 {
    let k : Shared<Sq> = share new Sq();
    var p : Pool<Sq> = new Pool<Sq>();
    p.run(k);
    println("n=${k.n.get()}");
    return 0;
}
```

**Workaround**: one stack frame per task, each owning its slot.
**Guard**: the program above builds.
**Size**: to be measured.
**Source**: requested by a server program, axle 0.25.0, 2026-12-22.

### §1168 — A class with a base class never frees the array a field assignment replaces 🟠

Replacing an array field frees the old array in a plain class. Add `extends` to the same class and nothing is freed, not even at the end. No message, no crash: memory grows for as long as the program runs.

**Repro**:

```axle
pub class Base { pub n : i32 = 0; Base() {} }
pub class Sub extends Base {
    b : u8[];
    Sub() { super(); self.b = new u8[8]; }
    pub fn set(mut self, own v : u8[]) : void { self.b = v; }
}
fn main() : i32 {
    var s : Sub = new Sub();
    for (i of 0..1000) { let v : u8[] = new u8[16]; s.set(own v); }
    return s.n;
}
```

`axle build --alloc-stats`: 1001 allocations, 1 free. The same class without its base: 1001 and 1001.

**Workaround**: `drop self.b;` before the assignment.
**Guard**: the program above, frees equal to allocations.
**Size**: to be measured.
**Source**: requested by a server program, axle 0.25.0, 2026-12-22.

### §1169 — A generic class that implements a trait cannot be passed as that trait 🟠

The program type-checks, then the build stops with "Global is external, but doesn't have external or weak linkage! ptr @Bus.post". Probably the family of `§1166`: a method of a generic class is declared and never emitted.

**Repro**:

```axle
pub trait Emitter { fn post(mut self, x : i32) : i32; }
pub trait Handler { fn handle(mut self, x : i32, mut e : Emitter) : i32; }
pub class Bus<H : Handler> : Emitter {
    h : H;
    Bus(own h : H) { self.h = h; }
    pub fn post(mut self, x : i32) : i32 { return self.h.handle(x, mut self); }
}
pub class Hd : Handler {
    Hd() {}
    pub fn handle(mut self, x : i32, mut e : Emitter) : i32 { return x > 0 ? e.post(x - 1) : 7; }
}
fn main() : i32 {
    var b : Bus<Hd> = new Bus<Hd>(new Hd());
    println("${b.post(3)}");
    return 0;
}
```

Seen with `axle run`.

Wider than the call: merely declaring a generic class that implements a trait, never instantiating
it, breaks any program that uses that trait as a value (parameter or `let` of the trait type). Same message,
`Global is external ... ptr @Look.get`.

```axle
trait Nm { fn name(self) : i32; }
trait Res { fn get(self) : i32; }
class Look<S : Nm> : Res { s : S; Look(own s : S) { self.s = s; } pub fn get(self) : i32 { return self.s.name(); } }
class Plain : Res { Plain() {} pub fn get(self) : i32 { return 7; } }
fn use_(r : Res) : i32 { return r.get(); }
fn main() : i32 { println("${use_(new Plain())}"); return 0; }
```

**Workaround**: a static method on a generic class that takes the parts as parameters.
**Guard**: the program above prints 7.
**Size**: to be measured.
**Source**: requested by a server program, axle 0.25.0, 2026-12-22.

### §1170 — A static call on a generic class does not parse as a statement 🟡

`G<i32>::run(3);` is read as the start of a declaration and refused ("a declaration begins with `let` or `var`"). The same call on the right of `let r : i32 =` is accepted.

**Repro**:

```axle
class G<T> { pub static fn run(x : T) : i32 { return 1; } }
fn main() : i32 { G<i32>::run(3); return 0; }
```

Seen with `axle run`.

**Workaround**: bind the result.
**Guard**: the program above builds.
**Size**: S
**Source**: requested by a server program, axle 0.25.0, 2026-12-22.

### §1172 — Ten shapes of plain code whose objects are never freed 🟠

Each row is ordinary code, accepted without a word, whose objects are never freed. All were met in one real program of a few thousand lines, where they are the main cost of writing it: a server runs for weeks. They may share one cause in `drop_insertion` (a value that is borrowed, projected or possibly returned is treated as retained). `§344`, `§824` and `§1168` look like neighbours.

Measured with `axle build --alloc-stats` (allocations / frees):

| Shape | Measure | Workaround |
|---|---|---|
| a method returns an array field, the caller binds or passes it; that field later grows through a function call | CASE=grow: 200 / 100 | give the class a copy method; no accessor that hands the array out |
| the same field returned through a function (`return same(self.f);`), then replaced by a store | 2 / 1 | return a copy |
| the `return` expression borrows from a local, or nests a temporary | borrowBad 150 / 100, nestBad 200 / 100 | bind each step to a local, return the last |
| a local is lent to a call whose result is then returned, even through a `let` | 350 / 250 | `drop` the local before `return` |
| a field receives the enum returned by a method of a local object | 100 / 0 | pass `x.method() as i32` to a function that answers a literal of the enum, and store that: 1000 / 1000 |
| one element-to-element move (`a[i] = a[j]`) exists anywhere for that array field: its objects are never freed, even where the move does not run | 250 / 50 in both cases; the same through a generic container that has a `swapRemove`, never called: 500 / 100 | never move; keep a `live` flag per slot |
| a temporary is made to the right of `||` | 50 / 0 | bind it first |
| an array element that was used is overwritten by a new object | 350 / 150 | `drop` the element first |
| a function has two object locals and returns one or the other | 200 / 100 | `drop` the first, build the second in its own function |
| a `var x = null` receives its object in the branches of an `if` | 4000 / 1000 at `-O0`, 2000 / 1000 at `-O3` | a `let` bound once, the choice made in a function that returns it |

**The first row reaches the whole program** (met again on 2026-12-23). One function that both grows an object and
binds what its getter returns is enough: every object of that class, made anywhere in the program, stops freeing
the array it grew into. The function may run once, or on another object. Nothing near the leak points to its cause.

```axle
// S1c: `borrow` runs once, on its own object; the 100 objects of `other` leak their array.
fn wider(old : u8[], n : i64) : u8[] { var b : u8[] = new u8[n]; b[0] = old[0]; return b; }

class Buf {
    data : u8[];
    Buf() { self.data = new u8[100]; }
    pub fn raw(self) : u8[] { return self.data; }
    pub fn grow(mut self, n : i64) : void { if (n > self.data.length) { self.data = wider(self.data, n); } }
}

fn borrow(mut b : Buf) : i32 { b.grow(200); let view : u8[] = b.raw(); return view[0] as i32; }
fn other() : void { var b : Buf = new Buf(); b.grow(150); }

fn main() : i32 {
    var one : Buf = new Buf();
    let r : i32 = borrow(mut one);
    for (i of 0..100) { other(); }
    return r;
}
```

| Variant, `-O 0 --alloc-stats` | allocations / frees |
|---|---|
| as written | 202 / 101 |
| `return b.raw()[0] as i32;`, no local | 202 / 202 |
| without `b.grow(200)` in `borrow` | 201 / 201 |
| without the view | 202 / 202 |

At `-O 2` and `-O 3` this small program is balanced (101 / 101): the arrays that are never freed are removed with
their allocation. A larger program keeps them. In a server, one such view in the LZ4 encoder made 12 of the 27 leak
cases of the package lose blocks at `-O 2`, in code that never calls LZ4; a case of 280 allocations freed 80.
**Workaround**: use the getter's result in place, or have the callee write into an array the caller owns.
**Guard**: S1c gives as many frees as allocations at `-O 0`.

**Repros** (each reads its case from the environment variable `CASE`):

```axle
// S1: binding a returned array field to a local (or passing it to a function that returns an array) makes the
// program never free the arrays that field later grows out of.
use std::sys::process::getEnv;

class Buf { data : u8[]; Buf() { self.data = new u8[16]; }
    pub fn raw(self) : u8[] { return self.data; }
    pub fn grow(mut self) : void { self.data = grown(self.data, 32); } }
fn grown(old : u8[], room : i32) : u8[] { var b : u8[] = new u8[room as i64]; if (b.length > 0 && old.length > 0) { b[0] = old[0]; } return b; }
fn digest(a : u8[]) : u8[] { var out : u8[] = new u8[4]; if (a.length > 0) { out[0] = a[0]; } return out; }
fn read(a : u8[]) : i64 { return a[0] as i64; }
fn main() : void {
    let c : string = getEnv("CASE");
    var sum : i64 = 0;
    for (i of 0..100) {
        if (c == "grow") { let b : Buf = new Buf(); b.grow(); }
        if (c == "bind") { let b : Buf = new Buf(); let r : u8[] = b.raw(); sum = sum + r[0] as i64; }
        if (c == "toArrayFn") { let b : Buf = new Buf(); let d : u8[] = digest(b.raw()); }
        if (c == "toIntFn") { let b : Buf = new Buf(); sum = sum + read(b.raw()); }
    }
    println("${sum}");
}
```

```axle
// S2: a local is not freed when the `return` expression borrows from it or nests a temporary.
use std::sys::process::getEnv;

class Buf { pub data : u8[]; Buf(n : i32) { self.data = new u8[n as i64]; }
    pub fn slice(self) : Buf { let out : Buf = new Buf(8); out.data[0] = self.data[0]; return out; } }

fn make() : Buf { return new Buf(64); }
fn borrowBad() : Buf { let w : Buf = new Buf(64); return w.slice(); }
fn borrowGood() : Buf { let w : Buf = new Buf(64); let out : Buf = w.slice(); return out; }
fn parse(b : Buf) : Buf { return b.slice(); }
fn nestBad() : Buf { return parse(make()); }
fn nestGood() : Buf { let b : Buf = make(); let out : Buf = parse(b); return out; }

fn main() : void {
    let c : string = getEnv("CASE");
    for (i of 0..50) {
        if (c == "borrowBad") { let r : Buf = borrowBad(); }
        if (c == "borrowGood") { let r : Buf = borrowGood(); }
        if (c == "nestBad") { let r : Buf = nestBad(); }
        if (c == "nestGood") { let r : Buf = nestGood(); }
    }
}
```

```axle
// S2b: a local lent to a call whose result is then returned is never freed.
use std::sys::process::getEnv;

class Buf { pub data : u8[]; pub n : i32 = 0; Buf() { self.data = new u8[4]; }
    pub fn push(mut self, v : i32) : void {
        if (self.n == (self.data.length as i32)) {
            let d : u8[] = new u8[(self.n * 2) as i64];
            for (i of 0..self.n) { d[i] = self.data[i]; }
            self.data = d;
        }
        self.data[self.n] = v as u8;
        self.n = self.n + 1;
    } }

enum Fault { None, Bad }

class Sink { total : i32 = 0; Sink() { }
    fn pack(mut self, mut b : Buf) : Fault { for (i of 0..100) { b.push(i); } return Fault::None; }
    fn put(mut self, b : Buf) : Fault { self.total = self.total + b.n; return Fault::None; }
    pub fn bad(mut self) : Fault { let b : Buf = new Buf(); let f : Fault = self.pack(mut b); let n : Fault = self.put(b); return n; }
    pub fn good(mut self) : Fault { let b : Buf = new Buf(); let f : Fault = self.pack(mut b); let n : Fault = self.put(b); drop b; return n; } }

fn main() : void {
    let c : string = getEnv("CASE");
    for (i of 0..50) {
        var s : Sink = new Sink();
        if (c == "bad") { s.bad(); }
        if (c == "good") { s.good(); }
    }
}
```

```axle
// S5: storing an enum returned by a method into a field leaks the object the method was called on.
use std::sys::process::getEnv;

enum Kind { A, B }
class Source { data : u8[]; Source() { self.data = new u8[64]; } pub fn kind(self) : Kind { return Kind::A; } }
class Keeper { kind : Kind = Kind::B; Keeper() { }
    pub fn bad(mut self) : void { let s : Source = new Source(); self.kind = s.kind(); }
    pub fn good(mut self) : void { let s : Source = new Source(); let k : Kind = s.kind(); } }

fn main() : void {
    let c : string = getEnv("CASE");
    for (i of 0..50) {
        var k : Keeper = new Keeper();
        if (c == "bad") { k.bad(); }
        if (c == "good") { k.good(); }
    }
}
```

```axle
use std::sys::process::getEnv;

class Item { data : u8[]; Item() { self.data = new u8[64]; } }

class Store {
    items : Item[];
    n     : i32 = 0;
    Store() { self.items = new Item[2]; }
    pub fn add(mut self) : void { let it : Item = new Item(); self.items[self.n] = it; self.n = self.n + 1; }
    pub fn swapRemove(mut self) : void { self.items[0] = self.items[1]; self.n = self.n - 1; }
}

fn main() : void {
    let c : string = getEnv("CASE");
    for (i of 0..50) {
        if (c == "add") { var s : Store = new Store(); s.add(); s.add(); }
        if (c == "swap") { var s : Store = new Store(); s.add(); s.add(); s.swapRemove(); }
    }
}
```

```axle
// S9: a temporary made right of `||` (or `&&`) is never freed.
use std::sys::process::getEnv;

fn take(b : u8[]) : bool { return b.length > 0; }
fn bad(skip : bool) : void { if (skip || !take(new u8[64])) { println("x"); } }
fn good(skip : bool) : void { let t : u8[] = new u8[64]; if (skip || !take(t)) { println("x"); } }

fn main() : void {
    let c : string = getEnv("CASE");
    let skip : bool = c == "never";
    for (i of 0..50) {
        if (c == "bad") { bad(skip); }
        if (c == "good") { good(skip); }
    }
}
```

```axle
// S10: an array element that is used, then overwritten by a new object, is not freed.
use std::sys::process::getEnv;

class Item { data : u8[]; Item() { self.data = new u8[64]; }
    pub fn close(mut self) : bool { self.data[0] = 0; return true; } }

class Store {
    items : Item[];
    used  : i32 = 0;
    Store() { self.items = new Item[1]; }
    pub fn open(mut self) : void {
        let it : Item = new Item();
        if (self.used == 1) { self.shut(); }
        self.items[0] = it;
        self.used = 1;
    }
    fn shut(mut self) : void { self.items[0].close(); self.used = 0; }
}

fn main() : void {
    let c : string = getEnv("CASE");
    for (i of 0..50) {
        if (c == "bad") { var s : Store = new Store(); s.open(); s.open(); s.open(); }
    }
}
```

```axle
// S11: two object locals of which one or the other is returned: they are not all freed.
use std::sys::process::getEnv;

class Table { rows : u8[]; pub why : i32 = 0; Table() { self.rows = new u8[64]; } }

fn bad(fail : bool) : Table {
    var table : Table = new Table();
    if (!fail) { return table; }
    var empty : Table = new Table();
    empty.why = 1;
    return empty;
}

fn refused() : Table { let empty : Table = new Table(); empty.why = 1; return empty; }
fn good(fail : bool) : Table {
    let table : Table = new Table();
    if (!fail) { return table; }
    drop table;
    return refused();
}

fn main() : void {
    let c : string = getEnv("CASE");
    for (i of 0..50) {
        if (c == "bad") { let t : Table = bad(true); }
        if (c == "good") { let t : Table = good(true); }
    }
}
```

```axle
// S9: `V=bad` leaks one Noise (3 blocks at -O0) per call, `V=good` nothing.
use std::sys::process::getEnv;

class Params {
    pub amps : f64[];
    Params() { self.amps = new f64[8]; }
}

class Rand {
    pub state : i64 = 1;
    Rand() {}
    pub fn next(mut self) : i64 { self.state = self.state * 31 + 1; return self.state; }
}

class Noise {
    pub perms : u8[];
    pub amps : f64[];
    Noise(n : i32) { self.perms = new u8[n as i64]; self.amps = new f64[8]; }
}

fn create(p : Params, mut r : Rand) : Noise {
    let n : Noise = new Noise(256);
    for (i of 0..n.perms.length) { n.perms[i] = (r.next() & 255) as u8; }
    for (i of 0..p.amps.length) { n.amps[i] = p.amps[i]; }
    return n;
}

fn read(n : Noise) : i32 { return n.perms[3] as i32; }

// `var x = null` assigned in branches.
fn make(seed : i32) : Noise { let p : Params = new Params(); var r : Rand = new Rand(); let n : Noise = create(p, mut r); return n; }
fn bad(i : i32) : i32 {
    var n : Noise | null = null;
    if (i % 2 == 0) { n = make(i); } else { n = make(i + 1); }
    if (n != null) { return read(n); }
    return 0;
}
fn good(i : i32) : i32 { let n : Noise = make(i); return read(n); }

fn main() : void {
    let which : string = getEnv("V");
    var t : i32 = 0;
    for (i of 0..1000) {
        if (which == "bad") { t += bad(i); } else { t += good(i); }
    }
    println("${t}");
}
```

**Guard**: each program above, frees equal to allocations in every case.
**Size**: to be measured; one cause or several is the first question.
**Source**: requested by a server program, axle 0.25.0, 2026-12-22.

### §1173 — A string literal holding `\0` stops codegen with an internal error 🟡

"Internal codegen error: interior NUL in string literal". The escape is accepted by the lexer and the checker.

**Repro**:

```axle
fn main() : i32 { let s : string = "a\0b"; println("${s.byteLength}"); return 0; }
```

**Guard**: the program above prints 3, or the escape is refused at the literal.
**Size**: S
**Source**: requested by a server program, axle 0.25.0, 2026-12-22.

### §1174 — `new S()` on a struct zero-fills and ignores the field defaults 🟠

A struct without a constructor accepts `new S()`, and every field is zero whatever its declared default.
`S {}` applies the defaults. The program compiles without a diagnostic and runs with the wrong values.

**Repro**:

```axle
pub struct P {
    pub step : i32 = -1;
    pub on : bool = true;
}

fn main() : i32 {
    let a : P = new P();
    let b : P = P {};
    println("new=${a.step},${a.on} literal=${b.step},${b.on}");
    return 0;
}
```

Prints `new=0,false literal=-1,true`.

**Guard**: both forms print `-1,true`, or `new` on a struct without a constructor is refused.
**Size**: S
**Source**: requested by a server program, axle 0.25.0, 2026-12-22.

### §1175 — An `own` parameter is not dropped when a callee's error leaves the function 🟠

The parameter is released when the `throw` is written in the function, not when the error of a call passes
through it.

**Repro**:

```axle
exception Bad { Bad(message : string) { super(message); } }
class Buf { data : u8[]; Buf() { self.data = new u8[8]; } }
fn check(b : Buf) : void ! Bad { throw Bad("no"); }
fn keep(own b : Buf) : void {}
fn pass(own b : Buf) : void ! Bad { check(b); keep(own b); }
fn main() : void {
    for (i of 0..100) {
        let b : Buf = new Buf();
        try { pass(own b); } catch e : Bad { }
    }
}
```

`axle build --alloc-stats` (`-O1`): 300 allocations, 100 frees. At `-O3` this small form is inlined and clean;
a variant choosing the path from an environment variable leaks at `-O3` too.
**Workaround**: catch in the function, record a flag, move the value, then throw. (`catch { drop b; throw }`
followed by `keep(own b)` is refused with E0506.)
**Guard**: the program above, frees equal to allocations.
**Size**: to be measured.
**Source**: requested by a server program, axle 0.25.0, 2026-12-22.

### §1176 — Overwriting an element of a `Shared<T>[]` does not release the old one 🟠

`features.md` already carries an unnumbered bullet, marked "To reconfirm" ("`removeAt` / `set` / overwrite of a
`Shared` slot needs a paired dec"). This confirms it for a plain array.

**Repro**:

```axle
class Big { d : i32[]; Big() { self.d = new i32[64]; } }
class Table {
    slots : Shared<Big>[];
    Table() { self.slots = new Shared<Big>[1]; }
    pub fn put(mut self) : void { let one : Shared<Big> = share new Big(); self.slots[0] = one; }
}
fn main() : void {
    var t : Table = new Table();
    for (r of 0..100) { t.put(); }
}
```

`--alloc-stats`: 101 allocations, 2 frees (201 / 2 at 200 rounds). Writing `null` first into a
`(Shared<Big> | null)[]` changes nothing, and `drop self.slots[0]` is refused (E0001).
**Workaround**: write each slot once and mutate the shared object; or build a new array on every change.
**Guard**: the program above, frees equal to allocations.
**Size**: M.
**Source**: requested by a server program, axle 0.25.0, 2026-12-22.

### §1177 — A function that assigns a field from its `own` parameter in two places stops the field freeing what it replaces 🟠

Two assignments of one field from the same `own` parameter in one function (two branches, or an early return)
and NO replacement of that field is freed any more, including those made elsewhere. Plain and `Shared` owners
alike. Values made with `new` or bound locally are not affected.

**Repro**:

```axle
class C { d : i32[]; C() { self.d = new i32[8]; } }
class M {
    c : C;
    M() { self.c = new C(); }
    pub fn put(mut self, own c : C, odd : bool) : void { if (odd) { self.c = c; } else { self.c = c; } }
}
fn main() : void {
    var m : M = new M();
    for (r of 0..100) { let c : C = new C(); m.put(own c, (r & 1) == 1); }
}
```

`--alloc-stats`: 202 allocations, 2 frees (402 / 2 at 200 rounds). With one assignment: 202 / 202.
**Workaround**: one assignment per function; other paths call that function.
**Guard**: the program above, frees equal to allocations.
**Size**: to be measured.
**Source**: requested by a server program, axle 0.25.0, 2026-12-22.

### §1180 — A string built from a field of a factory-made object leaks the object 🟠

Unlike the `return`-borrows row of §1172, binding the string to a local first does not help.

**Repro**:

```axle
class Id {
    pub readonly path : string;
    Id(path : string) { self.path = path + ""; }
    pub static fn parse(t : string) : Id | null {
        if (t.byteLength == 0) { return null; }
        return new Id(t + "!");
    }
}
fn tagged(t : string) : string {
    let id : Id | null = Id::parse(t);
    if (id == null) { return ""; }
    let got : Id = id;
    let out : string = "tags/" + got.path;
    return out;
}
fn main() : void {
    var total : i64 = 0;
    for (r of 0..100) { let s : string = tagged("stone_${r}"); total = total + s.byteLength; }
    println("${total}");
}
```

`--alloc-stats` shows one block unfreed per call at `-O1` (a non-null factory too). A small program may be
clean at `-O3` when the factory is inlined; with several callers it leaks at `-O3` too.
**Workaround**: give the object (or the field) to a helper function that does the concatenation.
**Guard**: the program above, frees equal to allocations at `-O1`.
**Size**: to be measured.
**Source**: requested by a server program, axle 0.25.0, 2026-12-22.

### §1181 — Whether an array frees its class elements depends on how each value reached it 🟠

An element stored from a `new` (bound or not) or straight from a call is freed with the array. An element
stored from a call result bound with `let` first is not. One such store changes it for the whole field.
Nothing at the site says which: a `drop()` loop that is needed in one case is a double free in the other.

**Repro**:

```axle
class Item { pub d : i32[]; Item() { self.d = new i32[8]; } }
fn make() : Item { let it : Item = new Item(); return it; }
class H {
    items : Item[];
    H() { self.items = new Item[4]; for (i of 0..4) { let it : Item = make(); self.items[i] = it; } }
}
fn main() : void { for (r of 0..100) { var h : H = new H(); } }
```

`--alloc-stats`: 8 blocks per round unfreed. With `self.items[i] = make();`: all freed. Adding
`drop() { for (i of 0..4) { drop self.items[i]; } }` cures the bound form and turns the direct form into heap
corruption (0xC0000374). The same at `-O1` and `-O3`. Elements stored from an `own` parameter were freed by
the array in a small program, not in a larger one (an array of objects whose loop is needed): measure each.
**Workaround**: pick one store form per field, and keep or remove the `drop()` loop by `--alloc-stats`.
**Guard**: both store forms freed by the array, and `drop arr[i]` on an array-owned element refused or harmless.
**Size**: to be measured.
**Source**: requested by a server program, axle 0.25.0, 2026-12-22.

### §1182 — `getMessage()` leaks one block per catch below `-O3` 🟡

**Repro**:

```axle
exception Bad { Bad(m : string) { super(m); } }
fn fail(i : i32) : void ! Bad { throw Bad("bad ${i}"); }
fn main() : void {
    var total : i64 = 0;
    for (r of 0..100) {
        try { fail(r); } catch e : Bad { let w : string = e.getMessage(); total = total + w.byteLength; }
    }
    println("${total}");
}
```

`--alloc-stats`: 200 allocations, 100 frees at `-O0` to `-O2`; 100 / 100 at `-O3`. With `e.message + ""`:
100 / 100. In one program holding both, the `e.message` catch also leaked at `-O1`.
**Workaround**: `e.message + ""`.
**Guard**: the program above, frees equal to allocations at `-O1`.
**Size**: S.
**Source**: requested by a server program, axle 0.25.0, 2026-12-22.

### §1183 — `ArrayList<Shared<T>>` as a field type is refused 🟡

As a local it compiles and runs; `north-star.md` lists collections of `Shared` elements as shipped.

**Repro**:

```axle
use std::collections::ArrayList;
class A { A() {} }
class H { v : ArrayList<Shared<A>>; H() { self.v = new ArrayList<Shared<A>>(); } }
fn main() : void {}
```

E0001 "type argument #1 of `ArrayList` has no flat ABI representation", then E0014 "Undefined type: A".
**Workaround**: a `Shared<T>[]` grown by hand (see §1176).
**Guard**: the program above compiles.
**Size**: to be measured.
**Source**: requested by a server program, axle 0.25.0, 2026-12-22.

### §1184 — A value-returning body that ends in a void call passes `check` and breaks codegen 🟡

**Repro**:

```axle
fn g() : i32 { println("x"); }
fn main() : i32 { let s : i32 = g(); println("${s}"); return 0; }
```

`axle check` succeeds; `axle run` stops with "Internal codegen error: IR-assembly invariant violated: return
does not match the declared type". (A body with a `return` on one path only is correctly refused, E0009.)
**Workaround**: write the `return`.
**Guard**: the program above is refused by `check`.
**Size**: S.
**Source**: requested by a server program, axle 0.25.0, 2026-12-22.

### §1185 — `fmt` refuses `exception X extends Exception`, which `check` accepts 🟡

**Repro**:

```axle
exception X extends Exception {
    X(m : string) { super(m); }
}
fn main() : void {}
```

`axle fmt`: "not formatted, formatting would change the program: token 2 changed from
Identifier("extends") to LBrace". The documented form has no `extends`.
**Workaround**: `exception X { ... }`.
**Guard**: `check` and `fmt` agree (the clause is refused, or printed).
**Size**: S.
**Source**: requested by a server program, axle 0.25.0, 2026-12-22.

### §1189 — A runtime-built `string` is never freed in fourteen plain shapes 🟠

`--alloc-stats` reports `allocs=0` for these programs (a string the runtime builds is counted at neither end),
so only the peak memory of the process shows it.

**Repro**: each line run in a loop of 300,000 then 600,000 rounds at `-O 2`; the peak working set grows with
the rounds, by about 65 bytes for each string kept.

```axle
fn made(n : i32) : string { return "a value long enough to be on the heap ${n}"; }

made(i) == "x"                                    // as a value; also "x" == made(i)
"${made(i)}" == "x"                               // two strings kept
made(i) + "a" == "x"                              // two strings kept
made(i).startsWith("b")
let s : string = i % 2 == 0 ? made(i) : "";
let words : string[] = [made(i), made(i + 1)];    // then words[0] + ""

struct Pair { a : string; n : i32; }
let p : Pair = Pair { a: made(i), n: i };         // p dies

// `t` is lost on the path that does not return it.
fn early(n : i32) : string { let t : string = made(n); if (n % 2 == 0) { return ""; } return t; }
fn either(n : i32) : string { let t : string = made(n); return n % 2 == 0 ? t : "x"; }
fn copied(n : i32) : string { let t : string = made(n); return n % 2 == 0 ? t + "" : "x" + ""; }
// `t` is lost when the function throws.
fn fails(n : i32) : string ! E { let t : string = made(n); if (n % 2 == 0) { throw E("no"); } return t; }

// A class field that once held a literal, its default "" included, keeps every value it is given.
class Holder { text : string = ""; fn set(mut self, n : i32) : void { self.text = made(n); } }
self.text = self.text + "abc";

// `t` stays when a branch copies it into a class field, taken or not.
let t : string = made(n);
if (n < 0) { h.text = t + ""; }
```

These are flat: `size(made(i))`, `made(i).byteLength`, `made(i).trim().byteLength`, `let s = made(i); s == "x"`,
`if (made(i) != "x") { return 1; }`, `s = made(i)` on a local, `ArrayList<string>`, `s[0] = made(i)` on a
`string[]`, `made(i) + made(i + 1)`, a `string | null` returned and narrowed.

A server hits them on every request: names compared, error texts, components decoded.
**Workaround**: bind the call to a `let` before comparing it. None for a struct or class field.
**Wanted**: a string value that knows whether its buffer is owned (a bit in its header is enough), so that every
drop is safe whether it holds a literal or not; and strings counted by `--alloc-stats`, on both ends.
**Guard**: the shapes above in a loop, with a flat peak.
**Size**: to be measured.
**Source**: requested by a server program, axle 0.25.0, 2026-12-23.

### §1190 — An atomic held by a class field is never freed 🟠

**Repro**:

```axle
use std::concurrent::AtomicI32;

class Cell { writer : AtomicI32; Cell() { self.writer = new AtomicI32(0); }
    pub fn read(self) : i32 { return self.writer.get(); } }
fn main() : i32 {
    var sum : i64 = 0;
    for (i of 0..1200000) { let c : Cell = new Cell(); sum += c.read() as i64; }
    println("${sum}");
    return 0;
}
```

Peak memory at `-O 2`: 9 MB for 300,000 rounds, 14 MB for 600,000, 24 MB for 1,200,000: 16 bytes for each `Cell`
that dies. The same atomic in a local is freed (flat at 4.5 MB). `--alloc-stats` does not see it, as in §1189.
A chunk column holds one, so a server keeps 16 bytes for every chunk it ever loaded.
**Workaround**: none found but to do without the field.
**Guard**: the program above, with a flat peak.
**Size**: to be measured.
**Source**: requested by a server program, axle 0.25.0, 2026-12-23.

### §1192 — An `own` parameter returned on one path only is never freed on the other 🟠

Close to the "two object locals" row of §1172, here with a parameter, and at every level.

**Repro**:

```axle
class Box { pub data : i32[]; pub n : i32; Box(n : i32) { self.data = new i32[8]; self.n = n; } }
fn makeBox(n : i32) : Box { let b : Box = new Box(n); return b; }
fn either(own b : Box, keep : bool) : Box {
    if (!keep) { let other : Box = new Box(4); return other; }
    return b;
}
fn main() : i32 {
    var sum : i64 = 0;
    for (i of 0..1000) { let b : Box = either(makeBox(i), i % 2 == 0); sum += b.n as i64; }
    println("${sum}");
    return 0;
}
```

`--alloc-stats` at `-O 1`, `-O 2` and `-O 3`: 3001 allocations, 2001 frees.
**Workaround**: `drop b;` before the other `return`.
**Guard**: the program above, frees equal to allocations.
**Size**: to be measured.
**Source**: requested by a server program, axle 0.25.0, 2026-12-23.

### §1194 — An enum or a closure held by an abandoned task keeps what it owns 🟢

A task given up while it waits releases the fields its frame descriptor names. `DropEnumPayload` and
`DropClosureEnv` name no field of it (`frame/release.rs`, `FrameSlots::released_slot` answers nothing for
both), so the object in an enum's payload and a closure's environment stay allocated. A task that runs to its
end releases both.
**Repro**: a function that holds `Got::Full(new Node(1))` across a `sleep(1000)`, launched and awaited with
`timeout(1)`.
**What blocks**: `SlotDropKind` has no entry for a release that depends on a tag or on an environment's layout;
`FrameArrayDrop` shows the way, a release codegen emits as a function of its own.
**Guard**: the resident size on a gradient of abandoned tasks: the runtime's releases are not counted by
`--alloc-stats`.
**Size**: M.

### §1199 — A choice between two owners still leaks when it is returned, or held in an enum 🟠

Four shapes of `c ? <first> : <second>` withhold a release. None frees twice.

| Shape | What stays allocated |
|---|---|
| `return c ? a : b;` with `a` or `b` a local, or a field | every object of the two sides: the body does not say which local leaves |
| `read(c ? Got::Full(new Node(1)) : …)`, an enum with no name | the payload |
| an enum read out of a field into a name that also receives another value, reassigned or kept across a wait | the payload, which the object holding the field no longer releases |
| `x = c ? new Node(1) : new Node(2);` | the object made last |

**Repro**:

```axle
class Node { pub n : i32; Node(v : i32) { self.n = v; } drop() { println("drop ${self.n}"); } }
fn give(c : i32) : Node { let a = new Node(1); let b = new Node(2); return c == 1 ? a : b; }
fn main() : i32 { let x = give(1); return x.n - 1; }
```

`-O 0 --alloc-stats`: 2 allocations, 0 frees.
**Lead**: the return is the case of a flag per local, set on the branch that gives it away; the locals'
flags exist (`bindings/drop_flags.rs`), the `return` door does not reach into the branches of its value.
**Guard**: `chosen_value_matrix.rs` holds each pair, and `Case::leaks` names these: a fix takes its pairs out.
**Size**: M.

### §1210 — A named object is leaked when a cleanup raises over its `return` 🟢

A `return` computes its value, then a `finally` or a `defer` raises: the value has no
receiver, and `Walker::leave_with` releases it there when the `return` made it. Four
shapes are left out, always towards a leak:

```axle
fn f(n : i32) : Node ! Boom {
    let named = new Node(n);
    try { return named; } finally { boom(n); }   // raises: `named` is never released
}
```

- an object or a buffer read from a local: its release is withdrawn for the whole body
  because one path hands it out, so nothing is owed on the edge that did not;
- a local moved into the returned value before the `try` (`return new Box(own a)`),
  for the same reason once the raise comes before the value is made;
- a choice (`return c ? new A() : new A()`), which `FreshStorage` answers `Wrapper`;
- an array literal, whose tier is decided after this pass.

**Where**: `crates/2-sema/axle_sema_passes/src/hir_passes/memory/drop_insertion/walk/exit_value.rs`
**Docs**: `docs/internal/sema/transforms/drop-insertion/exits.md`
**Guard.** `exceptions/value_abandoned_by_a_raising_cleanup_is_released.axle`, with these four functions added.
**Size**: M

### §1201 — A field of type `B : Port` cannot be passed where a `Port` is expected 🟠

Inside a generic class, a value of the type parameter does not convert to the trait that bounds it. Neighbour of
`§1169`, which is about the generic class itself passed as its trait.
**Repro**: E0001, "Argument type mismatch: expected Port, found T0".

```axle
trait Port { fn call(mut self) : void; }
class Fake : Port { pub fn call(mut self) : void {} }
fn feed(mut port : Port) : void { port.call(); }
class Engine<B : Port> {
    pub port : B;
    Engine(own port : B) { self.port = port; }
    pub fn run(mut self) : void { feed(mut self.port); }
}
fn main() : void { var e : Engine<Fake> = new Engine<Fake>(new Fake()); e.run(); }
```

**Workaround**: no type parameter: the functions take `mut port : Port`.
**Guard**: the program above, in `compile_pass`.
**Size**: to be measured.
**Source**: requested by a server program, axle 0.25.0, 2026-12-23.

### §1202 — A generic class given as argument to a generic trait loses its own arguments 🟠

`class ByFirst : Order<Holder<i32>>` is refused with E0001 "class `Holder` is not generic", although `Holder<T>` is
declared generic just above. A second E0001 follows: "expected Order<Holder<i32>*>, found ByFirst*".
**Repro**:

```axle
class Holder<T> { pub value : T; Holder(own value : T) { self.value = value; } }
trait Order<T> { fn less(self, items : T) : bool; }
class ByFirst : Order<Holder<i32>> {
    pub fn less(self, items : Holder<i32>) : bool { return items.value > 0; }
}
fn ask(order : Order<Holder<i32>>, items : Holder<i32>) : bool { return order.less(items); }
fn main() : i32 { let items : Holder<i32> = new Holder<i32>(1); return ask(new ByFirst(), items) ? 0 : 1; }
```

**Workaround**: a class of one's own, without type parameters, as the argument of the trait.
**Guard**: the program above exits 0.
**Size**: to be measured.
**Source**: requested by a server program, axle 0.25.0, 2026-12-23.

### §1203 — An owned local is never freed when the function returns through a ternary, or returns what a call made from it 🔴

No message, no `unsafe`; the leak grows with every call. Two shapes, the same at `-O 0` and `-O 2`:

```axle
use std::collections::ArrayList;
class Entries { pub names : ArrayList<string>; Entries() { self.names = new ArrayList<string>(); } }
fn copyOf(all : Entries) : Entries {
    let seed : i32 = all.names.size() as i32;
    var out : Entries = new Entries();
    out.names.add("x${seed}");
    return out;
}
fn ternary(copies : bool, seed : i32) : Entries {
    var out : Entries = new Entries();
    out.names.add("x${seed}");
    return copies ? copyOf(out) : out;
}
fn branch(copies : bool, seed : i32) : Entries {
    var out : Entries = new Entries();
    out.names.add("x${seed}");
    if (copies) { return copyOf(out); }
    return out;
}
```

Measured with `--alloc-stats`, 1000 calls, the result dropped by the caller (`copyOf` was a method there):

| function | `copies` | allocations | frees |
|---|---|---|---|
| `ternary` | false | 3000 | 0 |
| `ternary` | true | 6000 | 0 |
| `branch` | false | 3000 | 3000 |
| `branch` | true | 6000 | 3000 |

With `ternary` the caller does not free the result either. With `branch`, only the local given to `copyOf` stays.
Seen again in `let made = share b.build(); return made;`, where `b` is never freed.
Seen once more without a branch: a local whose field the callee fills, `var fault : Fault = new Fault(); return Held::make(names, mut fault);`,
where `make` does `fault.place = "${names.size()}";`. 40 calls: 160 allocations, 120 frees; 80 calls: 320 and 240. With
`let held : Held = Held::make(names, mut fault); return held;` every allocation is freed.
Seen again when the local, or a part of it, goes into the object returned: `let loaded = new Loaded(); return new Built(loaded.item());`,
where `Built` keeps nothing of it. At `-O 0`, 500 calls: 2500 allocations, 500 frees; 1000 calls: 5000 and 1000. The same with
`new Built(loaded)`, and with the result put in a local first (`let made = new Built(...); return made;`), so that workaround does
not hold here. Every allocation is freed when only a number read from the local is passed, or when `new Built(...)` moves to a
function that borrows the local. At `-O 2` LLVM removes the allocations of this small program; a real loader keeps the leak.
The `branch` shape is the third row of `§1172`; the ternary one is new, and loses everything.
**Workaround**: no ternary between owned objects; `drop out;` before returning what was made from it.
**Guard**: the four rows, frees equal to allocations.
**Size**: to be measured.
**Source**: requested by a server program, axle 0.25.0, 2026-12-23.

### §1204 — A class field read into a local anywhere is never freed again when it is replaced 🔴

One `let held : Part = holder.part;`, in this function or in another one, and every object that field later loses to
a replacement stays allocated. Nullable or not. Neighbour of the first shape of `§1172`, which needs an array and a
getter; this one needs neither.
**Repro**: 1000 allocations, 1 free, at `-O 0` and `-O 2`.

```axle
class Part { pub value : i32 = 0; Part(value : i32) { self.value = value; } }
class Holder { pub part : Part | null; Holder() { self.part = null; } }
fn look(h : Holder) : i32 {
    let held : Part | null = h.part;
    if (held == null) { return 0; }
    return held.value;
}
fn main() : i32 {
    var holder : Holder = new Holder();
    var sum : i32 = 0;
    for (i of 0..1000) { holder.part = new Part(i); sum += look(holder); }
    return sum * 0;
}
```

| variant | allocations | frees |
|---|---|---|
| replaced, never read | 1000 | 1000 |
| replaced, only compared with `null` | 1000 | 1000 |
| read into a local in the same function | 1000 | 1 |
| read into a local in another function (above) | 1000 | 1 |
| the same with a field `Part`, not nullable | 1001 | 1 |

**Workaround**: read through the field (`h.part.value`) without a local, or refill the object in place instead of
replacing it.
**Guard**: the five rows, frees equal to allocations.
**Size**: to be measured.
**Source**: requested by a server program, axle 0.25.0, 2026-12-23.

### §1212 — One checked nullable stored in an array, and no element is freed any more 🔴

A shape that switches off the release of the elements of an array of objects. It acts on the whole program, from
a function that is never called; nothing near the leak points to it. Neighbour of the element-to-element row of
`§1172`.

**Repro**: 500 allocations, 100 frees, at `-O 0` and `-O 2`. Only the arrays are freed, never their elements.

```axle
class Part { pub value : i32 = 0; Part(value : i32) { self.value = value; } }
class Table {
    pub parts : Part[];
    Table() { self.parts = new Part[4]; for (i of 0..4) { self.parts[i] = new Part(i); } }
}
fn make(i : i32) : Part | null { return new Part(i); }
fn neverCalled(mut t : Table) : void {
    let made : Part | null = make(1);
    if (made != null) { t.parts[0] = made; }
}
fn once() : void { var t : Table = new Table(); }
fn main() : i32 { for (i of 0..100) { once(); } return 0; }
```

| variant, `-O 0` and `-O 2` | allocations / frees |
|---|---|
| as written | 500 / 100 |
| storing `new Part(made.value)` in place of `made` | 500 / 500 |
| elements stored from a `new`, a `let` that is not nullable, or an `own` parameter | 500 / 500 |

**Workaround**: hold the elements as `Shared<T>`, or `drop` each one in the `drop()` of the owner.
**Guard**: the three rows, frees equal to allocations.
**Size**: to be measured.
**Source**: requested by a server program, axle 0.25.0, 2026-12-23.

### §1226 — The leaks the ownership journeys pin, reduced 🟠

`axle_cli/tests/integration/ownership_journeys/` crosses eight kinds of value with twenty-eight routes. Every accepted
pair reads back the right value and frees nothing twice; the ones that leak say by how many blocks in `Journey::leaked`. They reduce
to these shapes, on `class Node { pub v : i32; Node(v : i32) { self.v = v; } }`:

| Shape | Allocations / frees at `-O 0` |
|---|---|
| `s.kept = Pack { a: new Node(2) };` over a struct field that already holds one | 2 / 1 |
| `let a = new Node(4); return Pack { a: a };`, the struct built around a name | 1 / 0 |
| `eat(own p)`, with `p` a struct whose field is an enum with a payload | 1 / 0 |
| `n.cell = new Node(1); n.cell = null; n.cell = new Node(4); let c = n.cell;`, a nullable field read into a name | 2 / 1 |
| `xs[0] = new Cell(new Node(k));` in a loop, the slot read once as `xs[0].item.v` | 9 / 3 |
| `look(g)` with `g : Node[]` and `look` reading `it[1].v`: the elements are no longer released | 4 / 1 |
| `let c = cond ? own a : own b;` on two structs | 2 / 1 |

**Where**: `fields/field_plan.rs` for the first and the fourth, `returns_fresh` for the second, the synthesised
destructors of a struct for the third, `elements/elem_disqualifier` for the fifth and the sixth, the choice of `§1199`
for the last.
**Guard**: the counts of `Journey::leaked` go to zero; a pair that is balanced turns its test red until then.
**Size**: one lot per row.

### §1227 — A second name of an object given away still reads it 🔴

`eat(own a)` ends `a`: reading it again is E0501. Another name of the same object stays live, and reads memory `eat` has
released.

**Repro**: accepted, and prints whatever the block holds by then; expected E0501 at `b.v`.

```axle
class Node { pub v : i32[]; Node(n : i32) { self.v = new i32[n]; } }
fn eat(own n : Node) : i32 { return n.v[1]; }
fn main() : i32 {
    let a = new Node(4);
    let b = a;
    eat(own a);
    return b.v[1];
}
```

| Shape | Read after the gift |
|---|---|
| `let b = a; eat(own a);` | `b` |
| `let b = a; eat(own b);` | `a` |
| `let b = xs; eat(own xs);`, on an array | `b` |
| `let c = h.n; eat(own h);` | `c` |

**Where**: `hir_checks/ownership/flow/transfers.rs`, `consume_binding`: it ends one name, where a `drop` ends every name of
the object (`walk/stmt.rs`, `end_dependents`).
**What blocks**: a callee that keeps the object leaves the second name readable (`list.add(own a); b.v`). Refusing every
read would reject those programs, so the callee has to say whether it releases its parameter or keeps it.
**Docs**: `docs/internal/memory/ownership/flow-lattice.md`.
**Guard**: a `compile_fail` per row, and a `compile_pass` where the callee keeps the object.
**Size**: M.

### §1228 — A store between owners in a loop header stops the build 🟠

`a = b` written as the update of a `for`, or inside the test of a `while`, on two arrays, fails with `internal:
drop_insertion left this store with no verdict on the value it displaces`.

**Repro**:

```axle
fn main() : i32 {
    var a = new i32[4];
    var b = new i32[4];
    for (var k = 0; k < 2; a = b) { k = k + 1; }
    return a[0];
}
```

**Workaround**: write the store in the body.
**Where**: `drop_insertion/walk/stmt.rs`: the header of a loop is walked as an expression, and no reclaim reads a store
there.
**Guard**: the program above as a sample, with the same store in a `while` test.
**Size**: S.

### §1229 — What a loop that mixes two owners still leaks 🟠

A loop that stores one owner into another keeps its releases in snapshots taken ahead of it. Where a snapshot cannot be
taken, the storage is released by nobody. `axle_cli/tests/integration/loop_turns/` pins each shape with the number of
blocks it leaks.

| Shape | Why no snapshot |
|---|---|
| `a = b;`, then `return a`, `eat(own a)`, `new Box(own a)` or `drop a` | the value leaves with whichever storage the turns left in `a` |
| the owner is declared by the `for` header | nothing ahead of the loop can read it |
| the body is a task that waits | a cancelled frame names one slot per value |
| `a = b; b = make();` on each turn | the new value is read by both names on the next turn |
| `a = cond ? b : a;` | the choice files no release |
| `let c = make(); a = c;`, `a` holding `c` past its block and another name keeping the value `a` started with (4 of 14 blocks) | `c` has no exit that knows whether `a` still reads it, where `a = make();` parts `a` under a drop flag |

**Where**: `drop_insertion/reclaim/turns/` and `reclaim/store_rebind.rs`. A flag that says which storage a name holds would
answer the first row. For the last row, a store of a name made in its own block would be planned as the store of the
value itself (`bindings/flag_candidates/parted.rs`, `owner_of_stored`).
**Guard**: the `leaked` count of a shape goes to zero.
**Size**: M.

### §1230 — Four ownership leaks met while fixing others 🟠

Allocations and releases at `-O 0`, on `class Node { pub v : i32[]; }`:

| Shape | Allocations / releases |
|---|---|
| `drop a[i + 1];` on an array of four objects: no object of the array is released, where `drop a[i]` releases them all | 9 / 3 |
| `var b = p; b = new Node(3); if (c) { return eat(own b); } return b.v[1];`, `p` a parameter: the new object, on the path that keeps it | 3 / 1 |
| the same `b` handed to an object that keeps it: the caller's `p` as well, taken for a value the callee kept | 4 / 2 |
| `class Tup { pub pair : (Node, i32); }`: the object inside a tuple field | 2 / 0 |

**Where**: `elements/elem_disqualifier.rs` (`names_a_clearable_slot`) for the first, `bindings/caller_owned_params.rs`
(`leaves_by_an_unwalked_door`) for the second, `fields/field_plan.rs` for the last.
**Guard**: one sample per row, held to its allocation balance.
**Size**: S per row.

### §1231 — A nullable function cannot be called after its null check 🟢

A name narrowed from `((i32) => i32) | null` is a function, yet a call on it is resolved as a call to a declared one.

**Repro**: `E0002`, `Undefined function: g`; expected exit 4.

```axle
fn call(g : ((i32) => i32) | null) : i32 {
    if (g == null) { return 0; }
    return g(4);
}
fn main() : i32 { return call((x : i32) => x); }
```

**Workaround**: `let h : (i32) => i32 = g; return h(4);`, or a fallback bound first: `let h = g ?? other;`.
**Where**: the lookup of a callee by name, in the lowering of calls (`hir_builder/expr/dispatch/calls/`).
**Guard**: the program above as a sample.
**Size**: S.

### §1213 — `field?.method()` on a method that returns nothing stops the build with a codegen error 🟠

`self.counter?.add(mut data)`, where `add` returns `void`, passes the checks and then fails with
`Internal codegen error: diamond branches produced mismatched LLVM types`, a pointer against an integer, without a
line number. Same result at `-O 0` and `-O 2`.

```axle
class Counter {
    n : i32 = 0;
    Counter() {}
    pub fn add(mut self, mut data : u8[]) : void { self.n += 1; data[0] = 1; }
}
class Owner {
    counter : Counter | null;
    Owner() { self.counter = null; }
    pub fn run(mut self, mut data : u8[]) : void { self.counter?.add(mut data); }
}
fn main() : i32 {
    var o : Owner = new Owner();
    var data : u8[] = new u8[4];
    o.run(mut data);
    return 0;
}
```

**Workaround**: read the field into a local and test it against `null`; mind `§1204`.
**Guard**: the program above builds and exits with 0.
**Size**: to be measured.
**Source**: requested by a server program, axle 0.25.0, 2026-12-23.

### §1214 — A method that takes a generic instance cannot be called from a method declared above it 🟠

`Holder::take(new Box<i32>())` stops with `[E0001] Argument type mismatch: expected Box*, found Box<i32>*` when `take`
is declared further down the class than its caller. The type arguments of the parameter are missing at that point.
Same result for a method with `self`. Declared above its caller, the same method builds. Close to `§864`, which was
about names.

```axle
class Box<T> {
    Box() {
    }
}
class Holder {
    pub static fn run() : i32 {
        return Holder::take(new Box<i32>());
    }
    pub static fn take(values : Box<i32>) : i32 {
        return 0;
    }
}
fn main() : i32 {
    return Holder::run();
}
```

**Workaround**: declare the called method above its caller.
**Guard**: the program above, and its twin with `self`, build and exit with 0.
**Size**: to be measured.
**Source**: requested by a server program, axle 0.25.0, 2026-12-23.

### §1215 — `axle check --deep` fails with codegen errors on an `ArrayList` of a `std::concurrent` class, though the program builds 🟠

`axle check` passes and `axle build` succeeds, but `axle check --deep` prints five internal codegen errors: `return does not
match the declared type (declared i64, returned ptr)` twice, then `compare user-class operand lowers to a pointer` three
times. No line number. Creating the list and adding one element is enough. Same with `ArrayList<Thread>`; an `ArrayList` of a class
declared in the program is accepted.

```axle
use std::collections::ArrayList;
use std::concurrent::AtomicI32;

fn main() : i32 {
    var cells : ArrayList<AtomicI32> = new ArrayList<AtomicI32>();
    cells.add(new AtomicI32(1));
    return 0;
}
```

**Workaround**: hold the values in an array of handles, `Shared<T>[]`, or in fields.
**Guard**: `axle check --deep` accepts the program above.
**Size**: to be measured.
**Source**: requested by a server program, axle 0.25.0, 2026-12-23.

### §1216 — A class local lent to a call is never freed when the function returns the `enum` that call made 🔴

No message. The enum has no payload and refers to nothing, yet the local is kept as if the result held it. It is the
usual shape of a function that answers a fault code.

```axle
class Doc {
    pub held : i32[];
    Doc() { self.held = new i32[64]; }
}
enum Fault { None, Absent }
fn write(doc : Doc) : Fault { return Fault::None; }
fn once() : Fault {
    var doc : Doc = new Doc();
    let fault : Fault = write(doc);
    return fault;
}
fn main() : void {
    for (i of 0..1000) { let f : Fault = once(); }
}
```

Measured with `--alloc-stats` at `-O 0`, 1000 calls:

| what `once` returns | allocations | frees |
|---|---|---|
| the enum, through a local or directly | 2000 | 0 |
| an `i32` made by the same call | 1000 | 1000 |
| a struct of one `i32` made by the same call | 1000 | 1000 |
| an enum constant chosen by comparing the one received | 1000 | 1000 |
| the enum, after `drop doc;` | 2000 | 2000 |

At `-O 2` LLVM removes the allocations of this small program; a real one keeps the leak. Same family as `§1203`, but nothing
of the local can be in the result here.

**Workaround**: `drop` the local before the `return`.
**Guard**: the program above frees as many blocks as it allocates.
**Size**: to be measured.
**Source**: requested by a server program, axle 0.25.0, 2026-12-24.

### §1217 — A class local assigned to a nullable local that the function returns is never freed 🔴

```axle
class Doc {
    pub held : i32[];
    Doc() { self.held = new i32[64]; }
}
fn make(isRefused : bool) : Doc | null {
    var out : Doc | null = null;
    if (!isRefused) {
        var doc : Doc = new Doc();
        out = doc;
    }
    return out;
}
fn main() : void {
    for (i of 0..1000) { let made : Doc | null = make(false); }
}
```

Measured with `--alloc-stats` at `-O 0`, 1000 calls: 2000 allocations, 0 frees. With `out = new Doc();` and no
intermediate local, 2000 and 2000.

**Workaround**: assign the new object to the nullable local directly, or return from each branch.
**Guard**: the program above frees as many blocks as it allocates.
**Size**: to be measured.
**Source**: requested by a server program, axle 0.25.0, 2026-12-24.

### §1219 — An array literal kept in a local and returned is released by nobody 🟠

`return [ new Node(1) ];` hands the array and its objects to the caller, which releases them. Naming the array first
loses both: neither the callee nor the caller releases the buffer or what it holds.

```axle
class Node { pub v : i32; Node(v : i32) { self.v = v; } }
fn named() : Node[] {
    let xs : Node[] = [ new Node(1) ];
    return xs;
}
fn main() : i32 {
    let got : Node[] = named();
    return got[0].v - 1;
}
```

With `--alloc-stats` at `-O 0`, the program allocates two blocks and frees none; written `return [ new Node(1) ];`, it
frees both. The initialiser is a block that fills the buffer and names it, and the proof that a returned local is fresh
does not read through that block.

**Workaround**: return the literal directly.
**Guard**: the program above frees as many blocks as it allocates, for elements that are a scalar, an object and a string.
**Size**: to be measured.

### §1220 — An `https://` exchange blocks the carrier that runs its task 🟠

`__axle_tls_connect`, `__axle_tls_read` and `__axle_tls_write` block on a `TcpStream` in place, and their declarations in `axle/net/tls.axle` carry no `@wait(parks)`. A task that makes an `https://` request holds its carrier for the resolution, the handshake and every read, so the other tasks of that carrier stop. The same request over `http://` waits on a worker of the offload pool.

**Repro**: on one carrier, `spawn` a request to an `https://` server that accepts and then says nothing, and a task that counts turns of `sleep(10)`. The count stands still until the request ends.
**Where**: `crates/5-stdlib/axle_tls/src/stream.rs`, `crates/5-stdlib/axle_stdlib/axle/net/tls.axle`.
**Fix**: hand the three calls to the offload pool the way the socket verbs do. `axle_tls` does not depend on the runtime, so the hand-off belongs to a native of `axle_stdlib` in front of it, or the TLS state machine is driven over the `Socket` verbs.
**Workaround**: `Thread::run` for a long exchange.
**Guard**: the program above, whose count goes on while the request waits.
**Docs to update with it**: `docs/public/concurrency/sockets-dns-http.md` and `tasks-and-threads.md`.

### §1221 — A `Shared` made by a getter and passed straight to a method that stores it is never released 🔴

No message. The method keeps its own count; the one the getter returned is given back by nobody.

```axle
class Big { pub data : i32[]; Big() { self.data = new i32[100]; } }
class Holder {
    pub big : Shared<Big>;
    Holder() { let first : Shared<Big> = share new Big(); self.big = first; }
    pub fn replace(mut self, big : Shared<Big>) : void { self.big = big; }
}
class Source {
    big : Shared<Big>;
    Source(big : Shared<Big>) { self.big = big; }
    pub fn get(self) : Shared<Big> { return self.big; }
}
class Outer { pub holder : Holder; Outer() { self.holder = new Holder(); } }
fn round(source : Source) : i32 {
    var outer : Outer = new Outer();
    outer.holder.replace(source.get());
    return outer.holder.big.data[0];
}
fn main() : void {
    var sum : i32 = 0;
    for (i of 0..10) {
        let all : Shared<Big> = share new Big();
        let source : Source = new Source(all);
        sum += round(source) + i;
    }
    println("sum ${sum}");
}
```

Measured with `--alloc-stats`, the same at `-O 0` and `-O 2`: 30 allocations, 20 frees; twice the rounds, 60 and 40.
With `let taken : Shared<Big> = source.get();` before the call, 30 and 30.

A `replace` that only reads `big.data[0]` and stores nothing leaks as much: 30 allocations, 20 frees.

The result used in place leaks the same way: `return source.get().data[0];` in `round`, 10 rounds at `-O 0`, gives 10
allocations and 0 frees. `§1172` advises to use the result of a getter in place; that is wrong for a `Shared`.

The same in a generic class, in a loop over a `Shared[]`, when the result goes straight into a constructor argument: with
`crew.at(0) : Shared<Worker<G>>`, `new Lane<G>(round, crew.at(0))` twice a round for 100 rounds gives 700 allocations
and 500 frees; named first, 700 and 700. In a server it kept every generator of a session that was closed.

**Workaround**: name the result of the getter before the call.
**Guard**: the program above frees as many blocks as it allocates.
**Size**: to be measured.
**Source**: requested by a server program, axle 0.25.0, 2026-12-24.

### §1222 — An object made by a method call and passed straight as an argument, in a constructor, is never freed 🔴

```axle
class Box { pub data : i64[]; Box() { self.data = new i64[4 as i64]; } }
class Shelf {
    seen : i64 = 0;
    Shelf() {}
    pub fn put(mut self, box : Box) : void { self.seen += box.data.length; }
}
class Maker {
    made : i32 = 0;
    Maker() {}
    pub fn make(mut self) : Box { self.made += 1; return new Box(); }
}
class Owner {
    shelf : Shelf;
    Owner(mut maker : Maker) {
        self.shelf = new Shelf();
        self.shelf.put(maker.make());
    }
}
fn main() : void {
    var maker : Maker = new Maker();
    for (i of 0..1000) { var owner : Owner = new Owner(mut maker); }
}
```

Measured with `--alloc-stats` at `-O 0`: 3000 allocations, 1000 frees; the `Box` and its array stay. With
`let box : Box = maker.make();` before the call, 3000 and 3000. At `-O 1`, 2000 and 0; at `-O 2` LLVM removes the
allocations of this small program.

**Workaround**: name the object before the call.
**Guard**: the program above frees as many blocks as it allocates.
**Size**: to be measured.
**Source**: requested by a server program, axle 0.25.0, 2026-12-24.

### §1223 — A local array of `enum` values is never freed when the function returns one of its elements 🔴

```axle
enum Kind { One, Two }
fn kindOf(i : i32) : Kind {
    let kinds : Kind[] = [Kind::One, Kind::Two];
    return kinds[i];
}
fn main() : void {
    var twos : i32 = 0;
    for (i of 0..1000) { if (kindOf(i % 2) == Kind::Two) { twos += 1; } }
    println("${twos}");
}
```

Measured with `--alloc-stats`, the same at `-O 0` and `-O 2`: 1000 allocations, 0 frees. The same function over `i32`:
1000 and 1000. Same family as `§1216`: an `enum` without a payload is taken for a value that may hold the local.

**Workaround**: a `match`, or `Kind::from` on an `enum ... as i32`.
**Guard**: the program above frees as many blocks as it allocates.
**Size**: to be measured.
**Source**: requested by a server program, axle 0.25.0, 2026-12-24.

### §1224 — A `Shared` local lent to a call whose struct result is returned at once is never released 🔴

```axle
class Held { pub values : i64[]; Held(n : i64) { self.values = new i64[n]; } }
class Seat {
    held : Shared<Held>;
    Seat(n : i64) { self.held = share new Held(n); }
    pub fn get(self) : Shared<Held> { return self.held; }
}
struct Told { pub size : i64; }
fn tell(held : Shared<Held>) : Told { return Told { size: held.values.length }; }
fn returned(seat : Seat) : Told {
    let held : Shared<Held> = seat.get();
    return tell(held);
}
fn once(n : i64) : i64 {
    let seat : Seat = new Seat(n);
    return returned(seat).size;
}
fn main() : void {
    var a : i64 = 0;
    for (i of 0..1000) { a += once(64 + i % 2); }
    println("returned ${a}");
}
```

Measured with `--alloc-stats`, the same at `-O 0`, `-O 1` and `-O 2`: 1000 allocations, 0 frees. With
`let told : Told = tell(held); return told;`, 1000 and 1000. The struct holds one `i64` and cannot refer to the local.

**Workaround**: name the result before the `return`.
**Guard**: the program above frees as many blocks as it allocates.
**Size**: to be measured.
**Source**: requested by a server program, axle 0.25.0, 2026-12-24.

### §1233 — A `match` whose arms return, in a function that answers `T | null`, fails LLVM verification 🟡

```axle
fn pick(kind : i32) : i32 | null {
    match kind {
        0 => { return 5; },
        _ => { return null; },
    }
}

fn main() : void {
    println("${pick(0) == null}");
}
```

`axle build` answers « module failed LLVM verification: Invalid InsertValueInst operands! `%nullable.value =
insertvalue { i1, i32 } { i1 true, i32 undef }, i8 %match.val, 1` ». Same failure when the answer is an enum. The value
of the `match` itself, an `i8` that no arm produces, is wrapped as the result of the function. `axle check` accepts the
program; it is refused only once lowered.

**Workaround**: an `if` chain of `return`, which builds and answers right.
**Guard**: the program above builds and prints `false`; the same with an enum.
**Severity**: 🟡 (valid program refused by codegen, never a wrong binary).
**Source**: requested by a server program, axle 0.25.0, 2026-12-24.

### §1243 — A loop that copies an array of `Shared` becomes a raw copy that counts no reference: the handles are freed while in use 🔴

Memory corruption in a program with no `unsafe`, from `-O 1` up. Growing a list of `Shared` by hand is enough:

```axle
class Cell {
    pub n : i32;

    constructor(n : i32) {
        self.n = n;
    }
}

class Cells {
    items : Shared<Cell>[];

    constructor(count : i32) {
        self.items = new Shared<Cell>[count];
        for (i of 0..count) {
            self.items[i] = share new Cell(i);
        }
    }

    pub fn grow(mut self, used : i32, capacity : i32) : void {
        var bigger : Shared<Cell>[] = new Shared<Cell>[capacity];
        for (i of 0..used) {
            bigger[i] = self.items[i];
        }
        self.items = bigger;
    }

    pub fn first(self) : i32 {
        return self.items[0].n;
    }
}

fn main() : i32 {
    var sum : i64 = 0;
    for (r of 0..1000) {
        var cells : Cells = new Cells(8);
        cells.grow(8, 16);
        sum += cells.first() + 1;
    }
    println("${sum}");
    return 0;
}
```

| Level | Result |
|---|---|
| `-O 0` | prints 1000, 2,000 allocations, 2,000 frees |
| `-O 1`, `-O 2`, `-O 3` | aborts: « axle: shared refcount: strong count underflow » |

In a larger program nothing says so: a server died with `0xC0000374` (heap corruption) at the first client that connected, and the same list written as a generic `Vec<T>` died of a segmentation fault (exit 139).

**Cause**, read in `--emit=hir -O 1`:

```
var bigger : Shared<Cell>[] = new Shared<Cell>[param#2];
local#0[0..param#1] = self.field#0[0..param#1];
var __ret2 : Shared<Cell>[] = self.field#0;
self.field#0 = local#0;
free_array(local#2) [refcount_dec];
```

The loop has become a range copy, which adds no reference, while the old array is still released with `refcount_dec`: each handle loses a count that was never taken.

| Variant | At `-O 1` to `-O 3` |
|---|---|
| `bigger[i] = self.items[i];` | corrupts |
| the same, with `new Shared<Cell>[capacity as i64]` | corrupts |
| `bigger[i as i64] = self.items[i as i64];` | right |
| `let held : Shared<Cell> = self.items[i]; bigger[i] = held;` | right |

The two right forms are not recognised as a copy. `string[]` copied by the same loop is right.

**Fix**: the idiom refuses an element whose copy must do something (`Shared`, and any struct or enum that holds one), or the range copy takes one reference per element. The second keeps the speed for a grown list only if the pair with `refcount_dec` cancels: old array given up whole, nothing to count and nothing to drop.
**Workaround**: name the element before it is stored.
**Guard**: the program above at every level, frees equal to allocations; the same with a struct that holds a `Shared`, with a generic `Vec<T>`, and with a source array that stays in use after the copy.
**Severity**: 🔴 (valid program, memory freed while in use, silent).
**Size**: S
**See also** `§1244`: the same idiom, on numbers, loses an object.
**Source**: requested by a server program, axle 0.25.0, Windows 11, 2026-12-25.

### §1244 — An object is never freed when the function returns the plain array copy one of its methods made 🟠

```axle
class List {
    items : i32[];
    size : i32;

    constructor(size : i32) {
        self.items = new i32[size];
        self.size = size;
    }

    pub fn toArray(self) : i32[] {
        var out : i32[] = new i32[self.size];
        for (i of 0..self.size) {
            out[i] = self.items[i];
        }
        return out;
    }
}

@inline(never)
fn copyOfNew(size : i32) : i32[] {
    let list : List = new List(size);
    return list.toArray();
}

fn main() : i32 {
    var sum : i64 = 0;
    for (i of 0..100) {
        let a : i32[] = copyOfNew(8);
        sum += a[1];
    }
    println("${sum}");
    return 0;
}
```

Measured with `--alloc-stats`:

| Form | `-O 0` | `-O 1` |
|---|---|---|
| the program above | 200 allocations, 200 frees | 200 and **100** |
| `out[i as i64] = self.items[i as i64]`, `new i32[self.size as i64]` | 200, 200 | 200, 200 |
| `out[i] = self.items[i] + 1` | 200, 200 | 200, 200 |
| `let r : i32[] = list.toArray(); return r;` | 200, 200 | 200, 200 |

At `-O 2` LLVM removes the object of this small program. With a list filled by `push`, the loss stays: 400 allocations and 300 frees at `-O 1`, `-O 2` and `-O 3`.

**Probable cause**, not proved: once the loop is a range copy, the result is no longer seen as fresh but as a part of the receiver, so the receiver is kept for it. Same family as `§1203`.
**Workaround**: name the result before the `return`.
**Guard**: the four rows, frees equal to allocations; the list filled by `push` at `-O 2`.
**Severity**: 🟠 (silent leak, one object a call).
**Size**: to be measured.
**Source**: requested by a server program, axle 0.25.0, Windows 11, 2026-12-25.

### §1246 — The value a field held is never freed once any function names that field's value 🟠

```axle
class Pool {
    pub items : i32[];

    Pool() {
        self.items = new i32[8];
    }
}

class Tree {
    pub pool : Pool;

    Tree() {
        self.pool = new Pool();
    }
}

class Input {
    pub tree : Tree;

    Input() {
        self.tree = new Tree();
    }

    pub static fn over(own tree : Tree) : Input {
        var out : Input = new Input();
        out.tree = tree;
        return out;
    }
}
@inline(never)
fn step(i : i32) : i64 {
    var tree : Tree = new Tree();
    tree.pool.items[1] = i;
    let input : Input = Input::over(own tree);
    let t : Tree = input.tree;
    return t.pool.items[1] as i64;
}

fn main() : i32 {
    var sum : i64 = 0;
    for (i of 0..100) {
        sum += step(i);
    }
    println("${sum}");
    return 0;
}
```

| Level | Allocations | Frees |
|---|---|---|
| `-O 0`, `-O 1` | 700 | 400 |
| `-O 2` | 400 | 400 (the unused object is never made) |

The installed 0.25.0 and 0.25.0-dev (`bc9f595`) give the same counts. The constructor makes a `Tree`, `out.tree = tree` replaces it, and the replaced one is lost: three blocks a call. Reading `input.tree.pool.items[1]` without the name `t`, 700 are freed out of 700, at every level.

**What the compiler says** (`--emit=decisions`, on the larger program below): « drop_insertion declined(DisplacedValueShared): keep the value in the field alone: read it out without keeping a second name for it ». The name `t` is made after the store, on another object than the one displaced, and the displaced one has just been made by `new Input()` in the same body: nothing else can hold it.

**Regression in a larger program**: a decoder with this shape lost nothing with the installed 0.25.0 and loses the whole displaced object with 0.25.0-dev (`591dfe8`, then `bc9f595`), 278,000 blocks for one load of its tables. Which read of the field changed the verdict there is not known; the program above leaks with both.

**Fix**: a value displaced from an object made in the same body, whose field nothing has read since, is owned alone whatever the rest of the program does with the field. The verdict is taken per store, not per field.
**Workaround**: give the value to the constructor, so that nothing is displaced.
**Guard**: the program above at every level, frees equal to allocations; and its opposite, where the field is named before the store and the name used after it, must not free early.
**Severity**: 🟠 (silent leak, one object graph a call).
**Size**: to be measured.
**Source**: requested by a server program, Windows 11, 2026-12-25.
