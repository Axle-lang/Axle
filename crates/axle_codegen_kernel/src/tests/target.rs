//! Tests for [`crate::target::build_machine`] — the single
//! `TargetMachine` constructor — and [`crate::target::MachineCache`], its
//! per-owner memo. Cover the happy host-triple path, the `Static`
//! relocation variant (a static-release build must still construct a
//! machine), the unknown-triple error case, and the cache-hit reuse
//! (CONV-033).

use crate::target::{
    build_machine, MachineCache, MachineKey, TargetMachineError, DEFAULT_CODE_MODEL, DEFAULT_RELOC,
};
use inkwell::targets::{InitializationConfig, Target, TargetMachine, TargetTriple};
use inkwell::OptimizationLevel;
use std::rc::Rc;

/// Initialise the native target once so `Target::from_triple` on the
/// host triple resolves. Idempotent across tests in this process.
fn init_native() {
    Target::initialize_native(&InitializationConfig::default())
        .expect("native target must initialise for the machine tests");
}

/// The default (PIC) machine for the host triple must construct — the
/// path every emit / pass site rides.
#[test]
fn test_build_machine_host_triple_default_reloc_produces_machine() {
    init_native();
    let triple = TargetMachine::get_default_triple();

    let machine = build_machine(
        &triple,
        "",
        "",
        OptimizationLevel::None,
        DEFAULT_RELOC,
        DEFAULT_CODE_MODEL,
    );

    assert!(
        machine.is_ok(),
        "host-triple machine with the default relocation model must build"
    );
}

/// A `Static` relocation build (the static-release path) must also
/// construct a machine — the constructor cannot reject the model the
/// policy layer may pick.
#[test]
fn test_build_machine_static_reloc_is_constructible() {
    init_native();
    let triple = TargetMachine::get_default_triple();

    let machine = build_machine(
        &triple,
        "",
        "",
        OptimizationLevel::None,
        inkwell::targets::RelocMode::Static,
        DEFAULT_CODE_MODEL,
    );

    assert!(
        machine.is_ok(),
        "a Static relocation machine must be constructible for the host triple"
    );
}

/// An unresolvable triple must surface as `UnknownTriple`, not a panic —
/// the error case the caller maps onto a typed diagnostic.
#[test]
fn test_build_machine_unknown_triple_returns_unknown_triple_error() {
    let triple = TargetTriple::create("not-a-real-triple-zzz");

    let result = build_machine(
        &triple,
        "",
        "",
        OptimizationLevel::None,
        DEFAULT_RELOC,
        DEFAULT_CODE_MODEL,
    );

    assert!(
        matches!(result, Err(TargetMachineError::UnknownTriple(_))),
        "an unresolvable triple must yield UnknownTriple, got {result:?}"
    );
}

/// A second `get_or_try_build` with the same key must return the very
/// `Rc` the first built — same allocation — and must NOT re-invoke the
/// `build` closure, proving the memo short-circuits the LLVM subtarget
/// scrape rather than merely holding a value.
#[test]
fn test_machine_cache_second_lookup_reuses_the_cached_allocation() {
    init_native();
    let triple = TargetMachine::get_default_triple();
    let key: MachineKey = (
        triple.as_str().to_string_lossy().into_owned(),
        OptimizationLevel::None,
        DEFAULT_RELOC,
        DEFAULT_CODE_MODEL,
    );
    let mut cache = MachineCache::new();
    let mut builds = 0_u32;

    let build = |k: &MachineKey| build_machine(&TargetTriple::create(&k.0), "", "", k.1, k.2, k.3);

    let first = cache
        .get_or_try_build(key.clone(), |k| {
            builds += 1;
            build(k)
        })
        .expect("the host triple must build a generic target machine");
    let second = cache
        .get_or_try_build(key, |k| {
            builds += 1;
            build(k)
        })
        .expect("the cached host-triple machine must resolve");

    assert!(
        Rc::ptr_eq(&first, &second),
        "second lookup must hand back the cached allocation, not a rebuild"
    );
    assert_eq!(
        builds, 1,
        "build must run once: the cache hit must not re-invoke it"
    );
}
