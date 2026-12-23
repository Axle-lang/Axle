//! Systematic conformance of an emitted runtime declaration to its catalogue
//! row, read off real programs.
//!
//! `axle_codegen`'s runtime-attribute catalogue is a hand-written table of
//! claims about helpers whose bodies live in another crate. Its own suite holds
//! a row to the other rows and to the declared signature, and the isolated IR
//! guards (`cold_annotation_ir`, `shared_alloc_fold_keeps_noalias_ir`,
//! `native_malloc_import_keeps_allocator_attrs_ir`) each read one symbol — none
//! of them asks the whole table, over a real program, the question that keeps
//! the two halves honest: **does the declaration codegen emitted carry exactly
//! what the row projects?**
//!
//! This is that question. It compiles a corpus wide enough to reach every
//! family of the table, and holds each emitted `declare` to the plan
//! [`planned_runtime_attributes`] returns: every zero-payload column in both
//! directions, the return-position attributes LLVM prints inline, the
//! `allocsize` shape and the allocator string attributes by key **and value**,
//! and the `memory(…)` summary's presence. A column the row dropped is the same
//! drift as one it never asked for, and neither shows in an exit code — an
//! under-claim lets LLVM forward a load across a call that wrote it.
//!
//! The `memory(…)` **location** axis (`argmem` / `inaccessiblemem` / `other`)
//! is out of this scan: it is compared only where a row's shape is the point
//! (`test_a_readonly_runtime_query_declares_memory_read`). Reading it for every
//! row means re-rendering the kernel's spec as text here, which is a lock of
//! its own rather than a second spelling of the renderer.
//!
//! Read raw (`emit_ir_raw`): the property is what codegen *produced*. Even the
//! `-O1` pipeline runs `mem2reg` / `simplifycfg`, so a declaration's attribute
//! group is the one thing an optimiser pass is free to rewrite — and the row
//! describes the emission, not what survived the pipeline.

use std::collections::BTreeSet;

use axle_codegen::{AttrKind, FnAttrPlan};

use axle_codegen_lowering::FN_ALLOC_FAMILY;

use axle_common::abi::symbol;

use axle_codegen_lowering::runtime_attrs::planned_runtime_attributes;

use super::support::{attribute_group, raw_ir};

/// The samples the scan compiles, chosen to reach every family of the table:
/// the four launch/await doors, the arena and the huge tier, the exception
/// paths, the string producers, and the containers that grow and reference
/// count. A sample edited until it stops exercising a family lowers the
/// coverage floor below.
const CORPUS: [&str; 24] = [
    // The four launch doors, the coroutine, the join protocol and the waits.
    "tests/samples/compile_pass/concurrency/spawn_buffer_last_used_by_the_launch_is_the_tasks.axle",
    "tests/samples/compile_pass/concurrency/thread_create_then_run_then_join.axle",
    "tests/samples/compile_pass/concurrency/task_awaits_a_task.axle",
    "tests/samples/compile_pass/concurrency/spawn_waiting_worker.axle",
    "tests/samples/compile_pass/concurrency/spawn_of_a_ternary_wait_keeps_its_stack.axle",
    "tests/samples/compile_pass/concurrency/future_all_basic.axle",
    "tests/samples/compile_pass/concurrency/future_is_alive.axle",
    "tests/samples/compile_pass/concurrency/timeout_on_a_spawned_task_expires_and_the_task_runs_on.axle",
    "tests/samples/compile_pass/concurrency/thread_weak_upgrade_on_worker.axle",
    "tests/samples/compile_pass/concurrency/arena_across_suspend.axle",
    // Teardown: the two thread-result shapes, the huge tier, the arena.
    "tests/samples/compile_pass/memory/thread_result_struct_is_released.axle",
    "tests/samples/compile_pass/memory/thread_result_array_is_released.axle",
    "tests/samples/compile_pass/memory/array_local_huge_munmap.axle",
    // Exceptions, strings and the containers that grow and reference-count.
    "tests/samples/compile_pass/exceptions/caught_exception_message_reads_field_zero.axle",
    "tests/samples/compile_pass/strings/concat_inline_freed.axle",
    "tests/samples/compile_pass/strings/concat_with_primitives.axle",
    "tests/samples/compile_pass/classes/class_string_field_is_released_once.axle",
    "tests/samples/compile_pass/collections/arraylist_shared_many_grows_sum.axle",
    "tests/samples/compile_pass/collections/hashmap_int_survives_a_rehash.axle",
    "tests/samples/compile_pass/optimize/frontier/rc_atomic_shared_crosses_spawn.axle",
    // The wall clock, the vector builtins, and a program that only prints.
    "tests/samples/compile_pass/stdlib/system/sleep_blocks_and_the_wall_clock_measures_it.axle",
    "tests/samples/compile_pass/simd/load_store_reduce.axle",
    "tests/samples/compile_pass/hello.axle",
    "tests/samples/compile_pass/functions/user_function_shadows_a_prelude_builtin.axle",
];

/// Catalogued symbols the corpus is chosen to reach, one per family. Their
/// presence is what says the scan read real declarations rather than an empty
/// module, and each carries a distinct set of columns — an allocator with the
/// model, the exception poller whose `memory(read)` the CSE lever rests on, the
/// cold/noreturn abort path, a blocking lock that is deliberately not
/// `willreturn`, and the coroutine/await family that is not `nofree`. A sample
/// edited until it no longer declares one of these stopped covering its family.
const MUST_BE_REACHED: [&str; 9] = [
    symbol::MALLOC,
    symbol::HAS_EXCEPTION,
    symbol::UNHANDLED_EXCEPTION,
    symbol::TASK_SPAWN_RELEASING,
    symbol::AWAIT,
    symbol::CORO_CREATE,
    symbol::CORO_AWAIT,
    symbol::MUTEX_LOCK,
    symbol::JOIN_BEGIN,
];

/// How many catalogued symbols the corpus must declare. The corpus is built to
/// cover the table; a sample that stops declaring a family it was chosen for,
/// or a row renamed out from under a call site, lowers this. The count is the
/// coverage the corpus was picked for, not a property the scan proves by itself.
const REACHED_FLOOR: usize = 20;

/// The zero-payload attributes the catalogue can carry, by their IR spelling.
/// Every one is asserted in both directions on every declaration: a column the
/// row dropped and a column the row never asked for are the same silent drift,
/// and absence is the direction LLVM reads as its pessimistic default.
const CARRYING: [&str; 9] = [
    "nounwind",
    "noreturn",
    "nofree",
    "nosync",
    "willreturn",
    "cold",
    "speculatable",
    "noinline",
    "noalias",
];

/// One catalogued `declare` of the corpus.
struct CataloguedDeclaration {
    symbol: String,
    /// The sample that declares it, so a disagreement names a program a reader
    /// can reproduce it with.
    sample: &'static str,
    /// The `declare` line and the attribute group it names, joined — every
    /// attribute the emitted declaration carries, wherever LLVM prints it
    /// (return-position attributes inline on the line, the rest in `#N`).
    text: String,
}

/// The IR spelling the back-end attaches for `kind`, restricted to the
/// attributes a runtime catalogue row can carry.
///
/// Every other [`AttrKind`] (`mustprogress`, `nonnull`, the parameter-only
/// ones) is not a column of that table. A row that grows one is a new carry the
/// scan must be taught, so the caller reports the `None` as a disagreement
/// rather than skipping it.
fn catalogued_spelling(kind: AttrKind) -> Option<&'static str> {
    match kind {
        AttrKind::Nounwind => Some("nounwind"),
        AttrKind::Noreturn => Some("noreturn"),
        AttrKind::Nofree => Some("nofree"),
        AttrKind::Nosync => Some("nosync"),
        AttrKind::Willreturn => Some("willreturn"),
        AttrKind::Cold => Some("cold"),
        AttrKind::Speculatable => Some("speculatable"),
        AttrKind::Noinline => Some("noinline"),
        AttrKind::Noalias => Some("noalias"),
        _ => None,
    }
}

/// Every catalogued `declare` across the corpus, with the sample that emitted
/// it — so a disagreement names the program a reader can reproduce it with.
fn catalogued_declares() -> Vec<CataloguedDeclaration> {
    let mut found = Vec::new();
    for sample in CORPUS {
        let ir = raw_ir(sample);
        for line in ir.lines().map(str::trim) {
            let Some(rest) = line.strip_prefix("declare ") else {
                continue;
            };
            let Some(at) = rest.find('@') else {
                continue;
            };
            let after = &rest[at + 1..];
            let Some(open) = after.find('(') else {
                continue;
            };
            let name = after[..open].trim_matches('"').to_owned();
            if planned_runtime_attributes(&name).is_none() {
                continue;
            }
            let text = format!("{line} {}", attribute_group(&ir, line));
            found.push(CataloguedDeclaration {
                symbol: name,
                sample,
                text,
            });
        }
    }
    found
}

/// The row's `fn_attrs` and return attributes as a set of IR spellings, with
/// any uncatalogued [`AttrKind`] reported as a disagreement.
fn expected_carrying(
    plan: &FnAttrPlan,
    d: &CataloguedDeclaration,
    out: &mut Vec<String>,
) -> BTreeSet<&'static str> {
    let mut expected = BTreeSet::new();
    for kind in plan.fn_attrs.iter().chain(plan.ret.attrs.iter()) {
        match catalogued_spelling(*kind) {
            Some(spelling) => {
                expected.insert(spelling);
            }
            None => out.push(format!(
                "{}: the row plans `{kind:?}`, which the guard does not map to an IR \
                 spelling — teach it here:\n{}",
                d.symbol, d.text
            )),
        }
    }
    expected
}

/// Every catalogued declaration carries exactly its row's attributes — the
/// zero-payload columns, `allocsize`, the allocator string attributes and the
/// `memory(…)` summary — and nothing the row does not state.
#[test]
fn test_every_catalogued_declaration_carries_its_row_attributes() {
    let mut disagreements = Vec::new();
    for d in catalogued_declares() {
        let plan = planned_runtime_attributes(&d.symbol).expect("kept only catalogued symbols");
        let expected = expected_carrying(&plan, &d, &mut disagreements);

        // Every zero-payload column, both directions.
        for token in CARRYING {
            let want = expected.contains(token);
            let got = d.text.contains(token);
            if want != got {
                disagreements.push(format!(
                    "{}: `{token}` is {} the emitted declaration but the row {} it \
                     ({}):\n{}",
                    d.symbol,
                    if got { "on" } else { "missing from" },
                    if want { "plans" } else { "does not plan" },
                    d.sample,
                    d.text
                ));
            }
        }

        // `allocsize`, present iff the row is allocator-shaped.
        let want_allocsize = plan.allocsize.is_some();
        if d.text.contains("allocsize") != want_allocsize {
            disagreements.push(format!(
                "{}: `allocsize` is {} the declaration but the row {} it ({}):\n{}",
                d.symbol,
                if want_allocsize { "missing from" } else { "on" },
                if want_allocsize {
                    "plans"
                } else {
                    "does not plan"
                },
                d.sample,
                d.text
            ));
        }

        // The allocator string attribute, by key and by exact value.
        for (key, value) in &plan.strings {
            let token = format!("\"{key}\"=\"{value}\"");
            if !d.text.contains(&token) {
                disagreements.push(format!(
                    "{}: the row plans the string attribute {token}, absent from the \
                     declaration ({}):\n{}",
                    d.symbol, d.sample, d.text
                ));
            }
        }
        let want_family = plan
            .strings
            .iter()
            .any(|(k, _)| k.as_str() == FN_ALLOC_FAMILY);
        if d.text.contains(&format!("\"{FN_ALLOC_FAMILY}\"")) != want_family {
            disagreements.push(format!(
                "{}: the `{FN_ALLOC_FAMILY}` string attribute disagrees with the row \
                 ({}):\n{}",
                d.symbol, d.sample, d.text
            ));
        }

        // `allockind` is LLVM's integer attribute and prints as
        // `allockind("...")`; the inert string form must never appear.
        let printed_kind = plan
            .alloc_kind
            .map(|kind| format!("allockind(\"{}\")", kind.spelling()));
        if d.text.contains("\"allockind\"=") {
            disagreements.push(format!(
                "{}: `allockind` is attached as an inert string attribute ({}):\n{}",
                d.symbol, d.sample, d.text
            ));
        }
        match printed_kind {
            Some(token) if !d.text.contains(&token) => disagreements.push(format!(
                "{}: the row plans {token}, absent from the declaration ({}):\n{}",
                d.symbol, d.sample, d.text
            )),
            None if d.text.contains("allockind(") => disagreements.push(format!(
                "{}: the declaration carries `allockind` the row does not plan ({}):\n{}",
                d.symbol, d.sample, d.text
            )),
            _ => {}
        }

        // The `memory(…)` summary: bounded iff the row bounded it, and
        // `memory(none)` exactly for the total, read-write-nothing rows.
        let want_memory = plan.memory.is_some();
        if d.text.contains("memory(") != want_memory {
            disagreements.push(format!(
                "{}: the declaration {} a `memory(…)` summary but the row {} one ({}):\n{}",
                d.symbol,
                if want_memory { "is missing" } else { "carries" },
                if want_memory { "plans" } else { "states no" },
                d.sample,
                d.text
            ));
        }
        if let Some(spec) = plan.memory {
            let want_none = spec.pack() == 0;
            if d.text.contains("memory(none)") != want_none {
                disagreements.push(format!(
                    "{}: `memory(none)` is {} the declaration but the row's summary \
                     {} it ({}):\n{}",
                    d.symbol,
                    if !want_none { "on" } else { "missing from" },
                    if want_none { "plans" } else { "does not plan" },
                    d.sample,
                    d.text
                ));
            }
        }
    }
    assert!(
        disagreements.is_empty(),
        "a runtime declaration drifted from its catalogue row:\n{}",
        disagreements.join("\n")
    );
}

/// The scan is not passing over an empty set of declarations: the corpus
/// declares every family it was picked for, and at least the coverage floor.
#[test]
fn test_the_corpus_reaches_every_catalogue_family() {
    let reached: BTreeSet<String> = catalogued_declares()
        .into_iter()
        .map(|d| d.symbol)
        .collect();
    let missing: Vec<&str> = MUST_BE_REACHED
        .into_iter()
        .filter(|symbol| !reached.contains(*symbol))
        .collect();
    assert!(
        missing.is_empty(),
        "the corpus declares none of {missing:?}; it reached {reached:?}"
    );
    assert!(
        reached.len() >= REACHED_FLOOR,
        "the corpus declares {} catalogued symbols, under the {REACHED_FLOOR} it is \
         built to reach: {reached:?}",
        reached.len()
    );
}

/// The `memory(…)` summary's *value*, not just its presence: a whole-memory
/// reader declares `memory(read)`, LLVM's own spelling for the four-read
/// encoding. This is the CSE lever the string and exception hot paths rest on —
/// a `ReadOnly` row that reached LLVM as a narrower or absent summary would
/// reload what it could have reused, and the drift is invisible in an exit
/// code.
#[test]
fn test_a_readonly_runtime_query_declares_memory_read() {
    let declaration = catalogued_declares()
        .into_iter()
        .find(|d| d.symbol.as_str() == symbol::HAS_EXCEPTION)
        .unwrap_or_else(|| {
            panic!(
                "the corpus must declare {} — it is picked to cover the exception \
                 poller family",
                symbol::HAS_EXCEPTION
            )
        });
    assert!(
        declaration.text.contains("memory(read)"),
        "a readonly runtime query must be declared `memory(read)`; {} carries:\n{}",
        declaration.sample,
        declaration.text
    );
}
