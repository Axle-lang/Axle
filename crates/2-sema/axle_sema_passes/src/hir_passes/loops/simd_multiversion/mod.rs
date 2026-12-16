//! An `x86-64-v3` copy of each vector function, and an `x86-64-v4` copy of each
//! function that holds a 512-bit vector, entered when the host runs that level.
//!
//! A build compiled for the portable x86-64 level has 128-bit registers and no
//! FMA: an `f32x8` runs as two halves and an exact `.fma()` is a call into a
//! CPU-selected kernel. Most hosts have AVX2 and FMA, some have AVX-512, where
//! a 512-bit vector is one register and not two halves (v3) or four (build).
//! For a function whose body is vector code that a v3 build would run faster,
//! this pass appends a copy recorded in `HirProgram::x86_v3_copies` (codegen
//! compiles it for that CPU); for one that holds a 512-bit vector, a second copy
//! in `x86_v4_copies`. The original opens with the switches into them, the v4
//! test first:
//!
//! ```text
//! fn post(src, dst, n)              fn post(src, dst, n)
//! { body }                 ──►      { if (simd_host_runs_v4()) { return post$v4(src, dst, n); }
//!                                     if (simd_host_runs_v3()) { return post$v3(src, dst, n); }
//!                                     body }                          // the build's level
//!                                   fn post$v3(src, dst, n) { body }  // x86-64-v3
//!                                   fn post$v4(src, dst, n) { body }  // x86-64-v4
//! ```
//!
//! The switches read one byte `__axle_simd_init` wrote at startup: one load and
//! one predicted branch per entry and level, nothing inside the body. A call
//! from one copied function to another inside a copy goes straight to the
//! callee's copy, so a copy call tree never comes back through a switch.
//!
//! A function that calls an entered function on every iteration of a loop would
//! pay the switch and the call each pass. Such a function, when it is little
//! more than those loops, is entered itself, and one that holds more has the
//! loops moved out (see `outline`) and entered instead; its copy then calls the
//! callee's copy, which the copy asks LLVM to fold into the loop.
//!
//! Only a body an ordinary call can enter is copied (see `copyable`): a free
//! function, a static method or a method whose receiver is its first parameter
//! (its copy is a free function under the same receiver ABI), the program entry
//! included, that owns none of its parameters, returns a scalar, a vector or
//! nothing, neither throws nor allocates in the arena, and is no template,
//! native, async body, closure, constructor or destructor.
//!
//! No call between two levels carries a vector the levels pass differently: a
//! v3 body passes a 256-bit one in a single register where a build-level body
//! expects two, a v4 body a 512-bit one in a single register where a v3 body
//! uses two. So a switch opens only a function whose signature holds no vector
//! wider than the baseline, and a function that takes or returns one is copied
//! without a switch, as an inner copy only other copies of its level call.
//!
//! Entry: the transforms that restructure a body have run, and
//! `auto_vectorize` has not: the copies are made first, so each body's loops are
//! then planned for the level it runs at, the original for the build, each copy
//! for its own CPU. Exit: every copy is a function of its own with fresh node
//! ids, and `uses_simd` is set when one exists, so the startup probe that writes
//! the byte is emitted.

mod body_scan;
mod candidate;
mod contraction;
mod copy;
mod copyable;
mod gaining;
mod journal;
mod outline;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_entered_loops;
#[cfg(test)]
mod tests_float_gate;
#[cfg(test)]
mod tests_journal;
#[cfg(test)]
mod tests_refusal;

use std::collections::{HashMap, HashSet};

use axle_common::abi::fn_name;
use axle_common::limits;
use axle_common::{RuntimeUpgrade, SimdCapabilities};
use axle_hir_core::ids::{BuiltinId, FunctionId};
use axle_hir_core::naming;
use axle_hir_core::tables::builtins;

use axle_hir::program::{HirProgram, NodeIdAllocator};

use axle_sema_kernel::pass::Changed;

use crate::hir_analyses::effects::body_stamps;
use crate::hir_analyses::shared::call_graph;
use body_scan::BodyScan;
use candidate::{Selection, TierSelection};
use contraction::Contraction;
use copy::{CopySwitch, MethodBodies};
use gaining::GainingLoops;

/// The pass name every journal line of this module is filed under.
pub(crate) const PASS_LABEL: &str = "simd_multiversion";

/// Give every vector function a v3 copy, and every function holding a 512-bit
/// vector a v4 copy, when the build can switch to them. [`Changed::Yes`] once
/// one copy exists.
pub(crate) fn run(program: &mut HirProgram, simd: SimdCapabilities) -> Changed {
    if simd.runtime_upgrade != RuntimeUpgrade::X86V3 {
        return Changed::No;
    }
    let Some(host) = HostSwitches::builtin() else {
        return Changed::No;
    };
    // The probe's answers are kept for the outlining and the selection.
    let mut gaining = GainingLoops::at(simd.upgraded());
    if !holds_a_candidate(program, &mut gaining) {
        return Changed::No;
    }
    let mut already_outlined = HashSet::new();
    let outlined = outline_loops(
        program,
        &mut gaining,
        &HashSet::new(),
        &mut already_outlined,
    );
    let mut selection = Selection::of(program, &mut gaining);
    // The second round may replace this selection; only the installed one files.
    if selection.is_empty() {
        selection.file_journal();
        return outlined;
    }
    // The entries are known now: a loop that calls one on every iteration
    // moves out of a large function like any other hot loop.
    let entered: HashSet<FunctionId> = selection.v3.entries.iter().copied().collect();
    if outline_loops(program, &mut gaining, &entered, &mut already_outlined) == Changed::Yes {
        selection = Selection::of(program, &mut gaining);
    }
    selection.file_journal();
    install_copies(program, &selection, host);

    // A build with its own FMA unit fuses in the original too, so the copy
    // fusing is the same answer.
    let first_v3_entry = match simd.has_fma {
        true => None,
        false => selection.v3.first_entry(),
    };
    if let Some(first_entry) = first_v3_entry {
        Contraction::forbid_in(program, first_entry);
    }
    Changed::Yes
}

/// The builtins a switch asks whether the host runs a copy's level.
#[derive(Clone, Copy)]
struct HostSwitches {
    v3: BuiltinId,
    v4: BuiltinId,
}

impl HostSwitches {
    fn builtin() -> Option<Self> {
        Some(Self {
            v3: builtins::id_for(fn_name::SIMD_HOST_RUNS_V3)?,
            v4: builtins::id_for(fn_name::SIMD_HOST_RUNS_V4)?,
        })
    }
}

/// The copies made of one selection, each keyed by the function it copies.
struct TierCopies {
    v3: HashMap<FunctionId, FunctionId>,
    v4: HashMap<FunctionId, FunctionId>,
}

/// Whether the program holds wide work or a loop a copy would widen. A program
/// with neither gets no copy, and is spared the whole-program analyses.
fn holds_a_candidate(program: &HirProgram, gaining: &mut GainingLoops) -> bool {
    program
        .functions
        .iter()
        .any(|f| BodyScan::of(f, program).gains || !gaining.of(f).is_empty())
}

/// Move the hot loops that are better copied alone into functions of their
/// own. [`Changed::Yes`] once one moved.
///
/// The candidate filters read the template, arena and raise-set stamps, so
/// they are derived first when a transform spoiled them. A moved loop needs no
/// stamps derived for it: the scan refused every call that may throw and every
/// arena allocation, so its default stamps are its facts, and its caller lost
/// only code that had neither.
///
/// [`run`] asks twice, the second time once the entries are known, and a
/// function that gave a loop up in the first round may give another in the
/// second: the names of the second round continue the first's. A function a
/// round made out of a loop (`already_outlined`) is not asked for loops again.
fn outline_loops(
    program: &mut HirProgram,
    gaining: &mut GainingLoops,
    entered: &HashSet<FunctionId>,
    already_outlined: &mut HashSet<FunctionId>,
) -> Changed {
    body_stamps::ensure(program);
    let mut ids = program.take_node_id_allocator();
    let functions_before = program.functions.len();
    outline::outline_hot_loops(program, gaining, entered, already_outlined, &mut ids);
    program.restore_node_id_allocator(ids);
    match program.functions.len() > functions_before {
        true => Changed::Yes,
        false => Changed::No,
    }
}

/// Make the copies `selection` names, point each copy's calls at the copies of
/// its own level, and open every entry with the switches that reach them.
fn install_copies(program: &mut HirProgram, selection: &Selection, host: HostSwitches) {
    let mut ids = program.take_node_id_allocator();
    let copies = TierCopies {
        v3: make_copies(program, &selection.v3, naming::x86_v3_copy, &mut ids),
        v4: make_copies(program, &selection.v4, naming::x86_v4_copy, &mut ids),
    };

    let methods: MethodBodies = program.method_functions().collect();
    retarget_calls(program, &copies.v3, &[&copies.v3], &methods);
    retarget_calls(program, &copies.v4, &[&copies.v4, &copies.v3], &methods);

    let v4_entries: HashSet<FunctionId> = selection.v4.entries.iter().copied().collect();
    for source in &selection.v3.entries {
        let into_v4 = copies
            .v4
            .get(source)
            .filter(|_| v4_entries.contains(source))
            .map(|&copy| CopySwitch {
                copy,
                host_runs: host.v4,
            });
        let into_v3 = copies.v3.get(source).map(|&copy| CopySwitch {
            copy,
            host_runs: host.v3,
        });
        let switches: Vec<CopySwitch> = into_v4.into_iter().chain(into_v3).collect();
        if let Some(original) = program.functions.get_mut(source.index()) {
            copy::open_with_switches(original, &switches, &mut ids);
        }
    }
    program.restore_node_id_allocator(ids);

    demand_inlining_of_looped_copies(program, &copies);

    program.set_x86_v3_copies(copies.v3.values().copied().collect());
    program.set_x86_v4_copies(copies.v4.values().copied().collect());
    program.set_uses_simd();
}

/// Ask LLVM to fold a copy into the loop of another copy that calls it on
/// every iteration.
///
/// The cost model sees such a callee at its several uses and prices it as if
/// each fold added the whole body, so a body of a loop and a few dozen
/// statements stays a call per iteration, which is the cost entering the loop
/// once was to remove. A body on a call cycle is left alone: `alwaysinline`
/// there is an LLVM error. So is one past the size sema already judged worth
/// suggesting folding at.
fn demand_inlining_of_looped_copies(program: &mut HirProgram, copies: &TierCopies) {
    let made: HashSet<FunctionId> = copies
        .v3
        .values()
        .chain(copies.v4.values())
        .copied()
        .collect();
    let looped: HashSet<FunctionId> = made
        .iter()
        .filter_map(|id| program.functions.get(id.index()))
        .flat_map(|copy| BodyScan::of(copy, program).looped_callees)
        .filter(|callee| made.contains(callee))
        .collect();
    if looped.is_empty() {
        return;
    }

    let recursive = call_graph::recursive_functions(program);
    for callee in looped.difference(&recursive) {
        let Some(copy) = program.functions.get_mut(callee.index()) else {
            continue;
        };
        let small = copy.expanded_size as usize <= limits::INLINE_HINT_STMT_THRESHOLD;
        if small && !copy.is_kept_out_of_line() {
            copy.demand_inlining();
        }
    }
}

/// Point the calls inside each of `made` at the callee's copy, taking the
/// first of `ladder` that holds one.
fn retarget_calls(
    program: &mut HirProgram,
    made: &HashMap<FunctionId, FunctionId>,
    ladder: &[&HashMap<FunctionId, FunctionId>],
    methods: &MethodBodies,
) {
    for &copied in made.values() {
        if let Some(duplicate) = program.functions.get_mut(copied.index()) {
            copy::call_copies(duplicate, ladder, methods);
        }
    }
}

/// A copy of every function `tier` selects, entries and inner alike, named by
/// `name_of`, keyed by the function it copies. The originals are untouched, so
/// each copy is made from a body no switch has opened yet.
fn make_copies(
    program: &mut HirProgram,
    tier: &TierSelection,
    name_of: fn(&str) -> String,
    ids: &mut NodeIdAllocator,
) -> HashMap<FunctionId, FunctionId> {
    let mut copies = HashMap::new();
    for &source in tier.entries.iter().chain(&tier.inner) {
        let Some(original) = program.functions.get(source.index()) else {
            continue;
        };
        let duplicate = copy::tier_copy(original, ids, name_of);
        let copied = program.push_function(duplicate);
        copies.insert(source, copied);
    }
    copies
}
