//! The processors LLVM builds a machine for, by architecture.
//!
//! Entry: an architecture and a name that already reads as one processor name.
//! Exit: the fault the name carries there, or `None` when LLVM knows it and can
//! emit 64-bit code for it.
//!
//! LLVM's C API lists no processors and answers an unknown one by ending the
//! process, so the names are held here. They are the ones `llc -mcpu=help`
//! prints for the LLVM this crate links; a name LLVM gains is added here, and
//! the tests build a machine for every 64-bit row, so a name LLVM does not know
//! cannot stay in those tables. The 32-bit-only names exist to be refused with
//! the right words, and no test builds a machine for them.

use axle_common::edit_distance;
use axle_common::target::Arch;

use super::target_cpu::CpuNameFault;

/// The x86 processors and levels that run 64-bit code.
const X86_64_PROCESSORS: &[&str] = &[
    "alderlake",
    "amdfam10",
    "arrowlake",
    "arrowlake-s",
    "arrowlake_s",
    "athlon-fx",
    "athlon64",
    "athlon64-sse3",
    "atom",
    "atom_sse4_2",
    "atom_sse4_2_movbe",
    "barcelona",
    "bdver1",
    "bdver2",
    "bdver3",
    "bdver4",
    "bonnell",
    "broadwell",
    "btver1",
    "btver2",
    "cannonlake",
    "cascadelake",
    "clearwaterforest",
    "cooperlake",
    "core-avx-i",
    "core-avx2",
    "core2",
    "core_2_duo_sse4_1",
    "core_2_duo_ssse3",
    "core_2nd_gen_avx",
    "core_3rd_gen_avx",
    "core_4th_gen_avx",
    "core_4th_gen_avx_tsx",
    "core_5th_gen_avx",
    "core_5th_gen_avx_tsx",
    "core_aes_pclmulqdq",
    "core_i7_sse4_2",
    "corei7",
    "corei7-avx",
    "diamondrapids",
    "emeraldrapids",
    "generic",
    "goldmont",
    "goldmont-plus",
    "goldmont_plus",
    "gracemont",
    "grandridge",
    "graniterapids",
    "graniterapids-d",
    "graniterapids_d",
    "haswell",
    "icelake-client",
    "icelake-server",
    "icelake_client",
    "icelake_server",
    "ivybridge",
    "k8",
    "k8-sse3",
    "knl",
    "knm",
    "lunarlake",
    "meteorlake",
    "mic_avx512",
    "nehalem",
    "nocona",
    "opteron",
    "opteron-sse3",
    "pantherlake",
    "penryn",
    "raptorlake",
    "rocketlake",
    "sandybridge",
    "sapphirerapids",
    "sierraforest",
    "silvermont",
    "skx",
    "skylake",
    "skylake-avx512",
    "skylake_avx512",
    "slm",
    "tigerlake",
    "tremont",
    "westmere",
    "x86-64",
    "x86-64-v2",
    "x86-64-v3",
    "x86-64-v4",
    "znver1",
    "znver2",
    "znver3",
    "znver4",
    "znver5",
];

/// The x86 processors with no 64-bit mode: LLVM knows them, and ends the
/// process when asked for 64-bit code on one.
const X86_32_BIT_PROCESSORS: &[&str] = &[
    "athlon",
    "athlon-4",
    "athlon-mp",
    "athlon-tbird",
    "athlon-xp",
    "c3",
    "c3-2",
    "geode",
    "i386",
    "i486",
    "i586",
    "i686",
    "k6",
    "k6-2",
    "k6-3",
    "lakemont",
    "pentium",
    "pentium-m",
    "pentium-mmx",
    "pentium2",
    "pentium3",
    "pentium3m",
    "pentium4",
    "pentium4m",
    "pentium_4",
    "pentium_4_sse3",
    "pentium_ii",
    "pentium_iii",
    "pentium_iii_no_xmm_regs",
    "pentium_m",
    "pentium_mmx",
    "pentium_pro",
    "pentiumpro",
    "prescott",
    "winchip-c6",
    "winchip2",
    "yonah",
];

/// The AArch64 processors.
const AARCH64_PROCESSORS: &[&str] = &[
    "a64fx",
    "ampere1",
    "ampere1a",
    "ampere1b",
    "apple-a10",
    "apple-a11",
    "apple-a12",
    "apple-a13",
    "apple-a14",
    "apple-a15",
    "apple-a16",
    "apple-a17",
    "apple-a18",
    "apple-a7",
    "apple-a8",
    "apple-a9",
    "apple-m1",
    "apple-m2",
    "apple-m3",
    "apple-m4",
    "apple-s10",
    "apple-s4",
    "apple-s5",
    "apple-s6",
    "apple-s7",
    "apple-s8",
    "apple-s9",
    "carmel",
    "cobalt-100",
    "cortex-a320",
    "cortex-a34",
    "cortex-a35",
    "cortex-a510",
    "cortex-a520",
    "cortex-a520ae",
    "cortex-a53",
    "cortex-a55",
    "cortex-a57",
    "cortex-a65",
    "cortex-a65ae",
    "cortex-a710",
    "cortex-a715",
    "cortex-a72",
    "cortex-a720",
    "cortex-a720ae",
    "cortex-a725",
    "cortex-a73",
    "cortex-a75",
    "cortex-a76",
    "cortex-a76ae",
    "cortex-a77",
    "cortex-a78",
    "cortex-a78ae",
    "cortex-a78c",
    "cortex-r82",
    "cortex-r82ae",
    "cortex-x1",
    "cortex-x1c",
    "cortex-x2",
    "cortex-x3",
    "cortex-x4",
    "cortex-x925",
    "cyclone",
    "exynos-m3",
    "exynos-m4",
    "exynos-m5",
    "falkor",
    "fujitsu-monaka",
    "gb10",
    "generic",
    "grace",
    "kryo",
    "neoverse-512tvb",
    "neoverse-e1",
    "neoverse-n1",
    "neoverse-n2",
    "neoverse-n3",
    "neoverse-v1",
    "neoverse-v2",
    "neoverse-v3",
    "neoverse-v3ae",
    "olympus",
    "oryon-1",
    "saphira",
    "thunderx",
    "thunderx2t99",
    "thunderx3t110",
    "thunderxt81",
    "thunderxt83",
    "thunderxt88",
    "tsv110",
];

/// The processor names of one architecture.
#[derive(Debug, Clone, Copy)]
pub struct Processors {
    /// The names a 64-bit machine can be built for.
    sixty_four_bit: &'static [&'static str],
    /// The names LLVM knows that have no 64-bit mode.
    thirty_two_bit: &'static [&'static str],
}

impl Processors {
    /// The processors of `arch`.
    #[must_use]
    pub fn of(arch: Arch) -> Self {
        match arch {
            Arch::X86_64 => Self {
                sixty_four_bit: X86_64_PROCESSORS,
                thirty_two_bit: X86_32_BIT_PROCESSORS,
            },
            Arch::Aarch64 => Self {
                sixty_four_bit: AARCH64_PROCESSORS,
                thirty_two_bit: &[],
            },
        }
    }

    /// The names a 64-bit machine of this architecture can be built for, in
    /// the order of the table.
    #[must_use]
    pub fn names(&self) -> &'static [&'static str] {
        self.sixty_four_bit
    }

    /// The fault `name` carries as a processor of this architecture. LLVM
    /// compares names exactly, so `Haswell` is as unknown as `haswel`.
    #[must_use]
    pub fn fault_of(&self, name: &str) -> Option<CpuNameFault> {
        match self.sixty_four_bit.contains(&name) {
            true => None,
            false => Some(self.refusal_of(name)),
        }
    }

    /// Why `name`, which no 64-bit machine is built for, is refused.
    fn refusal_of(&self, name: &str) -> CpuNameFault {
        match self.thirty_two_bit.contains(&name) {
            true => CpuNameFault::ThirtyTwoBitProcessor,
            false => CpuNameFault::UnknownProcessor {
                closest: self.closest_to(name),
            },
        }
    }

    /// The 64-bit processor a misspelled `name` most likely meant.
    fn closest_to(&self, name: &str) -> Option<&'static str> {
        let lowered = name.to_ascii_lowercase();
        edit_distance::closest(&lowered, self.sixty_four_bit.iter().copied())
    }
}

#[cfg(test)]
mod tests {
    use std::env;
    use std::fs;
    use std::process;

    use axle_common::target::{Platform, Target};

    use crate::calls::FnParams;
    use crate::ir::Context;
    use crate::machine::{
        build_machine, pin_to_triple, verify_and_write, EmitFormat, OptLevel, DEFAULT_RELOC,
    };

    use super::*;

    #[test]
    fn test_fault_of_a_misspelled_processor_names_the_closest_one() {
        let x86 = Processors::of(Arch::X86_64);
        assert_eq!(
            x86.fault_of("haswel"),
            Some(CpuNameFault::UnknownProcessor {
                closest: Some("haswell")
            })
        );
        assert_eq!(
            x86.fault_of("Haswell"),
            Some(CpuNameFault::UnknownProcessor {
                closest: Some("haswell")
            }),
            "LLVM compares names exactly"
        );
        assert_eq!(
            x86.fault_of("no-such-processor-at-all"),
            Some(CpuNameFault::UnknownProcessor { closest: None })
        );
    }

    #[test]
    fn test_fault_of_a_processor_of_another_architecture_is_unknown() {
        assert!(Processors::of(Arch::X86_64).fault_of("apple-m1").is_some());
        assert!(Processors::of(Arch::Aarch64).fault_of("apple-m1").is_none());
        assert!(Processors::of(Arch::Aarch64).fault_of("znver3").is_some());
    }

    #[test]
    fn test_fault_of_a_processor_without_64_bit_mode_says_so() {
        assert_eq!(
            Processors::of(Arch::X86_64).fault_of("pentium4"),
            Some(CpuNameFault::ThirtyTwoBitProcessor)
        );
    }

    /// Emit one function for every accepted name. LLVM ends the process on a
    /// name it does not know or cannot run 64-bit code on, so a wrong row
    /// fails this test by killing it.
    #[test]
    fn test_every_accepted_processor_emits_an_object() {
        for arch in Arch::ALL {
            let triple = Target {
                os: Platform::Linux,
                arch,
            }
            .triple();
            for name in Processors::of(arch).sixty_four_bit {
                let machine = build_machine(triple, name, "", OptLevel::None, DEFAULT_RELOC)
                    .unwrap_or_else(|e| panic!("{name} on {triple}: {e:?}"));
                let ctx = Context::new();
                let module = ctx.open_module("probe");
                pin_to_triple(&module, triple);
                let signature = FnParams::new().fn_type_void(ctx.types());
                let f = module.declare_function("f", signature, None);
                let builder = ctx.open_builder();
                let ir = builder.ir();
                ir.position(ir.append_in(f, "entry"));
                ir.ret(None).expect("the return is emitted");

                let out = env::temp_dir().join(format!("axle_cpu_{}_{name}.o", process::id()));
                let emitted = verify_and_write(&machine, &module, EmitFormat::Object, &out);
                let _ = fs::remove_file(&out);
                assert!(emitted.is_ok(), "{name} on {triple}: {emitted:?}");
            }
        }
    }
}
