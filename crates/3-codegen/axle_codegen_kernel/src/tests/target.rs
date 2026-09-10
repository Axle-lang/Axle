//! Tests for [`crate::target::build_machine`] — the single
//! `TargetMachine` constructor — and [`crate::target::MachineCache`], its
//! per-owner memo. Cover the happy host-triple path, the `Static`
//! relocation variant (a static-release build must still construct a
//! machine), the unknown-triple error case, and the cache-hit reuse
//! (CONV-033).

use std::rc::Rc;

use inkwell::targets::{InitializationConfig, Target, TargetMachine, TargetTriple};
use inkwell::OptimizationLevel;

use crate::target::{
    build_machine, build_machine_for_key, MachineCache, MachineKey, Reloc, TargetMachineError,
    DEFAULT_CODE_MODEL, DEFAULT_RELOC,
};

/// Initialise the native target once so `Target::from_triple` on the
/// host triple resolves. Idempotent across tests in this process.
fn init_native() {
    Target::initialize_native(&InitializationConfig::default())
        .expect("native target must initialise for the machine tests");
}

/// The host-triple key at the default configuration, tuned for `cpu`.
fn host_key(cpu: &str) -> MachineKey {
    MachineKey {
        triple: TargetMachine::get_default_triple()
            .as_str()
            .to_string_lossy()
            .into_owned(),
        cpu: cpu.to_string(),
        features: String::new(),
        opt: OptimizationLevel::None,
        reloc: DEFAULT_RELOC,
        code_model: DEFAULT_CODE_MODEL,
    }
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
        Reloc::Static,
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
    let key = host_key("");
    let mut cache = MachineCache::new();
    let mut builds = 0_u32;

    let first = cache
        .get_or_try_build(key.clone(), |k| {
            builds += 1;
            build_machine_for_key(k)
        })
        .expect("the host triple must build a generic target machine");
    let second = cache
        .get_or_try_build(key, |k| {
            builds += 1;
            build_machine_for_key(k)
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

/// Two keys differing **only** in `cpu` are two machines. A key that omitted
/// the CPU string would serve the first (say, host-tuned) machine to the
/// second (generic) caller: same triple, silently the wrong subtarget, and
/// the emitted instructions come from a CPU the caller never asked for.
#[test]
fn test_machine_cache_distinct_cpu_builds_a_distinct_machine() {
    init_native();
    let mut cache = MachineCache::new();
    let mut builds = 0_u32;

    let generic = cache
        .get_or_try_build(host_key(""), |k| {
            builds += 1;
            build_machine_for_key(k)
        })
        .expect("the untuned host machine must build");
    let tuned = cache
        .get_or_try_build(host_key("generic"), |k| {
            builds += 1;
            build_machine_for_key(k)
        })
        .expect("a cpu-tuned host machine must build");

    assert_eq!(
        builds, 2,
        "a different cpu is a different machine: the memo must not answer with the first"
    );
    assert!(
        !Rc::ptr_eq(&generic, &tuned),
        "the two configurations must not share one TargetMachine allocation"
    );
}

/// Same for the feature string — `+avx2` and the defaults are different
/// machines even at an identical triple, cpu, and optimisation level.
#[test]
fn test_machine_cache_distinct_features_build_a_distinct_machine() {
    init_native();
    let mut cache = MachineCache::new();
    let mut builds = 0_u32;
    let mut featured = host_key("");
    featured.features = "+fast-unaligned-access".to_string();

    cache
        .get_or_try_build(host_key(""), |k| {
            builds += 1;
            build_machine_for_key(k)
        })
        .expect("the default-feature host machine must build");
    cache
        .get_or_try_build(featured, |k| {
            builds += 1;
            build_machine_for_key(k)
        })
        .expect("a feature-tuned host machine must build");

    assert_eq!(
        builds, 2,
        "a different feature string is a different machine"
    );
}

/// `build_machine_for_key` must read every parameter off the key — the
/// property that makes an out-of-key capture inexpressible. An unresolvable
/// triple in the key must therefore surface as `UnknownTriple`.
#[test]
fn test_build_machine_for_key_unknown_triple_returns_unknown_triple_error() {
    let mut key = host_key("");
    key.triple = "not-a-real-triple-zzz".to_string();

    let result = build_machine_for_key(&key);

    assert!(
        matches!(result, Err(TargetMachineError::UnknownTriple(_))),
        "an unresolvable triple in the key must yield UnknownTriple, got {result:?}"
    );
}

/// Each variant maps to the LLVM model it names.
///
/// The mapping is the type's whole content, and a swapped arm is invisible
/// downstream: the build succeeds, and the binary is position-dependent while
/// the link line was told it is not.
#[test]
fn test_reloc_maps_each_variant_to_its_llvm_model() {
    use inkwell::targets::RelocMode;

    assert_eq!(Reloc::Pic.to_llvm(), RelocMode::PIC);
    assert_eq!(Reloc::Static.to_llvm(), RelocMode::Static);
    assert_eq!(DEFAULT_RELOC, Reloc::Pic);
}
