//! Tests for [`crate::machine::build_machine`] — the single machine
//! constructor — and [`crate::machine::MachineCache`], its per-owner memo.
//! Cover the happy host-triple path, the `Static` relocation variant (a
//! static-release build must still construct a machine), the unknown-triple
//! error case, and the cache-hit reuse.

use std::rc::Rc;

use crate::ir::Context;
use crate::machine::{
    baseline_cpu, build_machine, build_machine_for_key, host_triple, pin_reloc_flags,
    pin_to_triple, records_pic, MachineCache, MachineKey, OptLevel, Reloc, TargetMachineError,
    DEFAULT_RELOC,
};

/// The host-triple key at the default configuration, tuned for `cpu`.
fn host_key(cpu: &str) -> MachineKey {
    MachineKey {
        triple: host_triple().to_string(),
        cpu: cpu.to_string(),
        features: String::new(),
        opt: OptLevel::None,
        reloc: DEFAULT_RELOC,
    }
}

/// The default CPU per architecture is the portable baseline, never the host's.
/// `x86-64-v2` (SSE4.2 and POPCNT) for x86-64, `generic` for AArch64
/// — the last assertion is what makes the mapping decision real rather than a
/// spelling: the wrong arch must not answer the other's name.
///
/// The x86-64 half carries exactly one feature, the tuning bit withdrawn from
/// the virtual-machine level; AArch64 states none. A feature added beside it
/// would otherwise be a silent change to every shipped binary.
#[test]
fn test_baseline_cpu_is_architecture_correct_with_the_one_tuning_correction() {
    let (x86, x86_feats) = baseline_cpu(axle_common::target::Arch::X86_64);
    assert_eq!(
        x86, "x86-64-v2",
        "x86-64's baseline is the v2 level, not the host's CPU and not the AVX2 one"
    );
    assert_eq!(
        x86_feats,
        crate::machine::X86_64_BASELINE_FEATURES,
        "a rotation must stay `rol` on hardware of this level, not become `shld`"
    );
    assert_eq!(
        x86_feats, "-fast-shld-rotate",
        "the correction is the `shld` tuning bit and nothing else"
    );

    let (arm, arm_feats) = baseline_cpu(axle_common::target::Arch::Aarch64);
    assert_eq!(
        arm, "generic",
        "AArch64 has no level above its generic model"
    );
    assert!(arm_feats.is_empty(), "AArch64 states no feature");
    assert_ne!(x86, arm, "the two architectures must not answer one name");
}

/// The default (PIC) machine for the host triple must construct — the
/// path every emit / pass site rides.
#[test]
fn test_build_machine_host_triple_default_reloc_produces_machine() {
    let machine = build_machine(host_triple(), "", "", OptLevel::None, DEFAULT_RELOC);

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
    let machine = build_machine(host_triple(), "", "", OptLevel::None, Reloc::Static);

    assert!(
        machine.is_ok(),
        "a Static relocation machine must be constructible for the host triple"
    );
}

/// An unresolvable triple must surface as `UnknownTriple`, not a panic —
/// the error case the caller maps onto a typed diagnostic.
#[test]
fn test_build_machine_unknown_triple_returns_unknown_triple_error() {
    let failure = build_machine(
        "not-a-real-triple-zzz",
        "",
        "",
        OptLevel::None,
        DEFAULT_RELOC,
    )
    .err();

    assert!(
        matches!(failure, Some(TargetMachineError::UnknownTriple(_))),
        "an unresolvable triple must yield UnknownTriple, got {failure:?}"
    );
}

/// A second `get_or_try_build` with the same key must return the very
/// `Rc` the first built — same allocation — and must NOT re-invoke the
/// `build` closure, proving the memo short-circuits the LLVM subtarget
/// scrape rather than merely holding a value.
#[test]
fn test_machine_cache_second_lookup_reuses_the_cached_allocation() {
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

    let failure = build_machine_for_key(&key).err();

    assert!(
        matches!(failure, Some(TargetMachineError::UnknownTriple(_))),
        "an unresolvable triple in the key must yield UnknownTriple, got {failure:?}"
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

    assert_eq!(
        crate::machine::target::reloc_mode(Reloc::Pic),
        RelocMode::PIC
    );
    assert_eq!(
        crate::machine::target::reloc_mode(Reloc::Static),
        RelocMode::Static
    );
    assert_eq!(DEFAULT_RELOC, Reloc::Pic);
}

// ── what a module records about the target it was built for ──────────────

/// Pinning the host triple installs a data layout. Without one LLVM falls back
/// to a 32-bit default where `i64` is `align 4`, which pessimises every
/// vectorised load the back end emits and shows up nowhere else.
#[test]
fn test_pin_to_triple_installs_a_data_layout_for_the_host() {
    let ctx = Context::new();
    let module = ctx.open_module("layout_probe");

    pin_to_triple(&module, host_triple());

    assert!(
        !module.data_layout().is_empty(),
        "the host triple must resolve to a data layout"
    );
}

/// A triple LLVM cannot resolve leaves the module on LLVM's own default rather
/// than failing: every triple reaching here was validated upstream, so a miss
/// means the linked LLVM lacks that backend and the emit still gates the
/// output.
#[test]
fn test_pin_to_triple_tolerates_a_triple_llvm_cannot_resolve() {
    let ctx = Context::new();
    let module = ctx.open_module("layout_junk");

    pin_to_triple(&module, "definitely-not-a-real-triple");

    assert_eq!(
        module.triple(),
        "definitely-not-a-real-triple",
        "the triple is recorded whether or not a layout could be scraped"
    );
}

/// A PIC build records both levels, and re-pinning is a no-op: a module flag is
/// write-once, and a second write is what `verify()` rejects.
#[test]
fn test_pin_reloc_flags_records_a_pic_build_idempotently() {
    let ctx = Context::new();
    let module = ctx.open_module("reloc_flags");
    pin_to_triple(&module, host_triple());

    assert!(
        !records_pic(&module),
        "pinning the triple alone states nothing about the relocation model"
    );

    pin_reloc_flags(&module, Reloc::Pic, ctx.types());
    pin_reloc_flags(&module, Reloc::Pic, ctx.types());

    assert!(records_pic(&module), "a PIC build must record its level");
    assert!(
        module.ir_text().contains("PIE Level"),
        "and the PIE level the linker reads beside it:
{}",
        module.ir_text()
    );
    assert!(
        module.verify().is_ok(),
        "re-pinning must not duplicate a module flag:
{}",
        module.ir_text()
    );
}

/// Two keys that differ only in the optimisation level are two machines: a cached
/// unoptimised machine must not answer a caller that asked for the aggressive
/// pipeline.
#[test]
fn test_machine_cache_distinct_opt_level_builds_a_distinct_machine() {
    let mut cache = MachineCache::new();
    let mut builds = 0_u32;
    let unoptimised = cache
        .get_or_try_build(host_key(""), |k| {
            builds += 1;
            build_machine_for_key(k)
        })
        .expect("the unoptimised host machine must build");
    let mut aggressive_key = host_key("");
    aggressive_key.opt = OptLevel::Aggressive;
    let aggressive = cache
        .get_or_try_build(aggressive_key, |k| {
            builds += 1;
            build_machine_for_key(k)
        })
        .expect("the aggressive host machine must build");

    assert_eq!(
        builds, 2,
        "a different optimisation level is a different machine"
    );
    assert!(
        !Rc::ptr_eq(&unoptimised, &aggressive),
        "the two levels must not share one TargetMachine allocation"
    );
}

/// Same for the relocation model: a static build and a PIC build of one triple are
/// two machines, because the relocations they emit differ.
#[test]
fn test_machine_cache_distinct_reloc_builds_a_distinct_machine() {
    let mut cache = MachineCache::new();
    let mut builds = 0_u32;
    let mut static_key = host_key("");
    static_key.reloc = Reloc::Static;

    cache
        .get_or_try_build(host_key(""), |k| {
            builds += 1;
            build_machine_for_key(k)
        })
        .expect("the PIC host machine must build");
    cache
        .get_or_try_build(static_key, |k| {
            builds += 1;
            build_machine_for_key(k)
        })
        .expect("the static host machine must build");

    assert_eq!(
        builds, 2,
        "a different relocation model is a different machine"
    );
}

/// A failed build is not a machine: the next lookup under the same key must run the
/// builder again rather than answer with the earlier failure.
#[test]
fn test_machine_cache_does_not_memoise_a_failed_build() {
    let mut cache = MachineCache::new();
    let mut attempts = 0_u32;

    let first = cache
        .get_or_try_build(host_key(""), |_| {
            attempts += 1;
            Err(TargetMachineError::MachineUnavailable)
        })
        .err();
    assert!(
        matches!(first, Some(TargetMachineError::MachineUnavailable)),
        "the first build's refusal is reported"
    );

    let second = cache.get_or_try_build(host_key(""), |k| {
        attempts += 1;
        build_machine_for_key(k)
    });
    assert!(second.is_ok(), "the retry must build the machine");
    assert_eq!(
        attempts, 2,
        "the failure must not be cached: the retry runs the builder"
    );
}

/// The builder's refusal reaches the caller unchanged, so the caller can map the
/// exact case onto its own diagnostic.
#[test]
fn test_machine_cache_passes_the_builders_error_through_unchanged() {
    let mut cache = MachineCache::new();

    let refusal = cache
        .get_or_try_build(host_key(""), |_| {
            Err(TargetMachineError::UnknownTriple("boom".to_string()))
        })
        .err();

    assert!(
        matches!(
            refusal,
            Some(TargetMachineError::UnknownTriple(ref detail)) if detail.as_str() == "boom"
        ),
        "the builder's UnknownTriple must not be replaced by another variant"
    );
}

/// LLVM reads the PIC level as an integer, and a PIC build records level two, the
/// value a `-fPIC -fPIE` compile writes, so the linker chooses PIE for it.
#[test]
fn test_pin_reloc_flags_records_the_pic_level_value_two() {
    let ctx = Context::new();
    let module = ctx.open_module("pic_value");

    pin_reloc_flags(&module, Reloc::Pic, ctx.types());

    assert!(
        module.ir_text().contains("\"PIC Level\", i32 2}"),
        "the PIC level must be recorded as the integer two:\n{}",
        module.ir_text()
    );
}

/// The triple a module is pinned to is the one it reports, verbatim.
#[test]
fn test_pin_to_triple_records_the_triple_it_was_given() {
    let ctx = Context::new();
    let module = ctx.open_module("triple_probe");

    pin_to_triple(&module, host_triple());

    assert_eq!(
        module.triple(),
        host_triple(),
        "the module must report the triple it was pinned to"
    );
}

/// The layout a pinned module carries is the layout of a machine for the same triple:
/// the module and the machine that will emit it must agree on sizes and alignments.
#[test]
fn test_pin_to_triple_gives_the_module_the_data_layout_of_a_machine_for_it() {
    let ctx = Context::new();
    let module = ctx.open_module("layout_match");
    pin_to_triple(&module, host_triple());
    let machine = build_machine(host_triple(), "generic", "", OptLevel::None, DEFAULT_RELOC)
        .expect("the host triple must yield a machine");

    assert_eq!(
        module.data_layout(),
        machine.data_layout(),
        "the pinned layout must be the machine's own"
    );
}

/// Re-pinning to a different triple replaces the layout: a kept layout would sit
/// under a triple it was not made for, the mismatch the pin exists to prevent.
#[test]
fn test_pin_to_triple_repinned_to_another_triple_takes_that_triples_layout() {
    const FIRST: &str = "x86_64-unknown-linux-gnu";
    const SECOND: &str = "aarch64-unknown-linux-gnu";
    let ctx = Context::new();
    let repinned = ctx.open_module("repinned");
    let fresh = ctx.open_module("fresh");
    let first_only = ctx.open_module("first_only");
    pin_to_triple(&first_only, FIRST);
    pin_to_triple(&fresh, SECOND);
    pin_to_triple(&repinned, FIRST);
    pin_to_triple(&repinned, SECOND);

    assert_ne!(
        first_only.data_layout(),
        fresh.data_layout(),
        "the two targets must disagree on layout for the probe to mean anything"
    );
    assert_eq!(
        repinned.data_layout(),
        fresh.data_layout(),
        "a re-pin must install the new triple's layout"
    );
}

/// A machine always reports the layout its target imposes, so a caller that reads it
/// back never receives an empty string to pass on.
#[test]
fn test_machine_data_layout_is_never_empty_for_the_host() {
    let machine = build_machine(host_triple(), "generic", "", OptLevel::None, DEFAULT_RELOC)
        .expect("the host triple must yield a machine");

    assert!(
        !machine.data_layout().is_empty(),
        "a machine must report the data layout of its target"
    );
}

/// A static build is position-*dependent*, so the flags stay off: they would
/// contradict the absolute relocations codegen emits, and a linker reading them
/// would choose PIE for an object that is not.
#[test]
fn test_pin_reloc_flags_records_nothing_for_a_static_build() {
    let ctx = Context::new();
    let module = ctx.open_module("reloc_flags_static");
    pin_to_triple(&module, host_triple());

    pin_reloc_flags(&module, Reloc::Static, ctx.types());

    assert!(!records_pic(&module), "a static build records no PIC level");
    assert!(
        !module.ir_text().contains("PIE Level"),
        "and no PIE level either:
{}",
        module.ir_text()
    );
}
