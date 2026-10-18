//! Which exported stdlib functions park their caller — the `wait` every
//! `HirFunctionExport` carries.
//!
//! A consumer receives the stdlib bodiless, so this build is the only place a
//! body can be read: an Axle-bodied wrapper around a parking native declares
//! nothing, and only its body says it parks. The derivation is the one
//! `async_check` runs on a user program (`axle_hir_facts::call::suspending`),
//! under the same trait policy — **expanded** through the dispatch rows — so a
//! stdlib body exports `Parks` exactly where a user body would be refused.
//!
//! The rule is [`exported_wait`]: the declaration, raised to `Parks` by what a
//! body reaches. The runtime build exports `runtime/lang`'s waits as the
//! declaration alone — the same answer only while no Axle body there reaches a
//! parking native.
//!
//! # Entry / exit invariants
//!
//! Entry: every stdlib module compiled, each against its siblings' *declared*
//! surface. Exit: one [`SuspendingFrames`] per module, derived with every
//! import a sibling was found to park seeded as parking — so a wait found in
//! one module reaches every module that calls it, however many hops away.

use std::collections::{HashMap, HashSet, VecDeque};

use axle_common::abi::symbol_dispatch;
use axle_hir::{FunctionId, HirFunction, HirProgram, TypeId, Wait};
use axle_hir_facts::call::from_hir::TraitPolicy;
use axle_hir_facts::call::suspending::{self, FrameSuspension, SuspendingFrames};

use super::metadata::is_own_function;
use super::method_links::{refuse_linked_own_methods, LinkedMethod};
use super::{ModuleOwnNames, ModuleRungs, ModuleThrows};

/// One compiled stdlib module: its path, its HIR and the AST-side tables the
/// metadata reads beside it.
pub(crate) type CompiledModule = (String, HirProgram, ModuleThrows, ModuleRungs);

/// Whether calling `f` may park its caller, as a consumer that receives it
/// bodiless must be told: what the declaration says, or what its body was found
/// to reach. An `async fn` never does — calling it mints a handle, and its
/// waits are its awaiter's.
fn exported_wait(frames: &SuspendingFrames, f: &HirFunction) -> Wait {
    if f.is_async {
        return Wait::Returns;
    }
    match (f.wait, frames.frame_suspension(f.id)) {
        (Wait::Parks, _) | (Wait::Returns, FrameSuspension::Suspends) => Wait::Parks,
        (Wait::Returns, FrameSuspension::DoesNotSuspend) => Wait::Returns,
    }
}

/// [`exported_wait`], once the word `f`'s declaration states has been held to
/// what the AST prediscovery read for it (`axle_sema::declared_bindings`,
/// carried on [`ModuleOwnNames::bindings`] under the same HIR name).
///
/// Every sibling was compiled against the prediscovered word; a lowering that
/// read the declaration differently would silently export a parking native as
/// not parking. So a divergence kills the build — a build bug, never a user
/// diagnostic.
pub(crate) fn agreed_wait(
    frames: &SuspendingFrames,
    f: &HirFunction,
    own: &ModuleOwnNames,
    path: &str,
) -> Wait {
    let prediscovered = own.bindings.of(&f.name).wait;
    assert_eq!(
        prediscovered, f.wait,
        "axle_stdlib build: `{}` in `{}` disagrees with itself about `@wait` — \
         the AST prediscovery read {:?}, the lowered HIR carries {:?}. The two \
         must derive the same word for the same declaration.",
        f.name, path, prediscovered, f.wait,
    );
    exported_wait(frames, f)
}

/// The symbol a module's own function links under — its `@link` symbol, or the
/// module mangling: the `link_symbol` an importer's synthesised copy carries,
/// so a wait found here is seeded there.
fn own_symbol(path: &str, f: &HirFunction) -> String {
    f.link_symbol
        .clone()
        .unwrap_or_else(|| symbol_dispatch::mangle(path, &f.name))
}

/// The dispatch rows `async_check` expands a trait call through, read off the
/// table sema stamped on `hir` and keyed by trait.
fn rows_by_trait(hir: &HirProgram) -> HashMap<TypeId, Vec<Vec<FunctionId>>> {
    let mut by_trait: HashMap<TypeId, Vec<Vec<FunctionId>>> = HashMap::new();
    for ((trait_id, _class), row) in &hir.trait_dispatch_rows {
        by_trait.entry(*trait_id).or_default().push(row.clone());
    }
    by_trait
}

/// Derive one module's frames with every import in `parking` seeded as parking.
fn derive_module(hir: &HirProgram, parking: &HashSet<String>) -> SuspendingFrames {
    let known: HashSet<FunctionId> = hir
        .functions
        .iter()
        .filter(|f| {
            f.link_symbol
                .as_ref()
                .is_some_and(|symbol| parking.contains(symbol))
        })
        .map(|f| f.id)
        .collect();
    let rows = rows_by_trait(hir);
    suspending::derive_with_known_parks(hir, TraitPolicy::Expand(&rows), &known)
        .unwrap_or_else(|e| panic!("the stdlib call graph must build to export its waits: {e}"))
}

/// Every module's frame-suspension fact, with the waits its siblings export.
///
/// A worklist: a module is derived again only when one of its imports is newly
/// found to park. The parking set only grows, so the work terminates.
///
/// Refused before any derivation when a module's own class method carries a
/// link symbol: the importer would not find it under that symbol, so the wait
/// it exports would stop at the module boundary ([`refuse_linked_own_methods`]).
pub(crate) fn frames_by_module(
    compiled: &[CompiledModule],
    own_by_module: &HashMap<String, ModuleOwnNames>,
) -> Result<Vec<SuspendingFrames>, LinkedMethod> {
    let empty_own = ModuleOwnNames::default();
    for (path, hir, _, _) in compiled {
        let own = own_by_module.get(path).unwrap_or(&empty_own);
        refuse_linked_own_methods(&hir.functions, |name| is_own_function(own, name))?;
    }
    // Which modules import each symbol: the ones to derive again once it parks.
    let mut importers: HashMap<&str, Vec<usize>> = HashMap::new();
    for (index, (_, hir, _, _)) in compiled.iter().enumerate() {
        for symbol in hir
            .functions
            .iter()
            .filter_map(|f| f.link_symbol.as_deref())
        {
            importers.entry(symbol).or_default().push(index);
        }
    }

    let mut parking: HashSet<String> = HashSet::new();
    let mut frames: Vec<Option<SuspendingFrames>> = compiled.iter().map(|_| None).collect();
    let mut queued: Vec<bool> = vec![true; compiled.len()];
    let mut pending: VecDeque<usize> = (0..compiled.len()).collect();
    while let Some(index) = pending.pop_front() {
        let Some((path, hir, _, _)) = compiled.get(index) else {
            continue;
        };
        if let Some(flag) = queued.get_mut(index) {
            *flag = false;
        }
        let module_frames = derive_module(hir, &parking);
        let own = own_by_module.get(path).unwrap_or(&empty_own);
        let found: Vec<String> = hir
            .functions
            .iter()
            .filter(|f| {
                is_own_function(own, &f.name) && exported_wait(&module_frames, f) == Wait::Parks
            })
            .map(|f| own_symbol(path, f))
            .filter(|symbol| !parking.contains(symbol))
            .collect();
        for symbol in found {
            for &importer in importers.get(symbol.as_str()).into_iter().flatten() {
                if let Some(flag) = queued.get_mut(importer) {
                    if !*flag {
                        *flag = true;
                        pending.push_back(importer);
                    }
                }
            }
            parking.insert(symbol);
        }
        if let Some(slot) = frames.get_mut(index) {
            *slot = Some(module_frames);
        }
    }
    Ok(frames
        .into_iter()
        .map(|derived| derived.expect("every module is derived at least once by the worklist"))
        .collect())
}
