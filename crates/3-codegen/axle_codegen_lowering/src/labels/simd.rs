//! Labels of the vector builtins and operators.

// SIMD vector ops
pub const LL_VEC_GEP: &str = "vec.gep";
/// The address of one lane of a gather.
pub const LL_VEC_GATHER_GEP: &str = "vec.gather.gep";
/// The pointer one lane of a raw-address gather reads through, from its integer
/// address.
pub const LL_VEC_GATHER_RAW_ADDRESS: &str = "vec.gather.raw.addr";
/// The vector of addresses a gather reads through.
pub const LL_VEC_GATHER_ADDRESSES: &str = "vec.gather.addrs";
/// A gather, whether one intrinsic or a chain of lane loads.
pub const LL_VEC_GATHER: &str = "vec.gather";
/// One lane of a gather read on its own, on a target with no gather instruction.
pub const LL_VEC_GATHER_LANE: &str = "vec.gather.lane";
pub const LL_VEC_LOAD: &str = "vec.load";
/// The wide read of whole records an interleaved load takes its member from.
pub const LL_VEC_LOAD_INTERLEAVED: &str = "vec.load.records";
/// The member an interleaved load keeps out of the records it read.
pub const LL_VEC_DEINTERLEAVE: &str = "vec.member";
pub const LL_VEC_FMA: &str = "vec.fma";
/// Role-named SSA labels for the runtime-FMA trampoline's spill slots
/// (`a`/`b`/`c` operand allocas + `out` result alloca) so an
/// `--emit=llvm` on an FMA kernel reads each slot by its role rather
/// than four identically-named `vec.fma` allocas.
pub const LL_VEC_FMA_A: &str = "vec.fma.a";
pub const LL_VEC_FMA_B: &str = "vec.fma.b";
pub const LL_VEC_FMA_C: &str = "vec.fma.c";
pub const LL_VEC_FMA_OUT: &str = "vec.fma.out";
pub const LL_VEC_SPLAT: &str = "vec.splat";
/// The CPU-level byte `__axle_simd_init` wrote, as the switch into a
/// function's `x86-64-v3` or `x86-64-v4` copy loads it.
pub const LL_SIMD_CPU_LEVEL: &str = "simd.cpu.level";
/// Whether that level is at least the one a copy's switch tests for.
pub const LL_SIMD_HOST_RUNS: &str = "simd.host.runs";
/// The lanes of a literal constructor (`f32x4(1.0, …)`), named apart from a
/// splat so a dump shows which of the two built the vector.
pub const LL_VEC_LITERAL: &str = "vec.literal";
pub const LL_VEC_REDUCE_FADD: &str = "vec.reduce.fadd";
/// Integer horizontal-add reduction result. Distinct from
/// `LL_VEC_REDUCE_FADD` so an `i32x4.sum()` reads as
/// `%vec.reduce.iadd = call @llvm.vector.reduce.add.*` instead of
/// mislabelling the integer reduce as `fadd`.
pub const LL_VEC_REDUCE_IADD: &str = "vec.reduce.iadd";
pub const LL_VEC_REDUCE_FMAX: &str = "vec.reduce.fmax";
pub const LL_VEC_REDUCE_FMIN: &str = "vec.reduce.fmin";
/// Integer horizontal min/max reduction results, for the reason
/// `LL_VEC_REDUCE_IADD` exists: an `i32x4.max()` lowers to
/// `llvm.vector.reduce.smax` (or `umax`), and naming its result
/// `%vec.reduce.fmax` tells a dump reader the lane is a float.
pub const LL_VEC_REDUCE_IMAX: &str = "vec.reduce.imax";
pub const LL_VEC_REDUCE_IMIN: &str = "vec.reduce.imin";
pub const LL_VEC_SELECT: &str = "vec.select";
pub const LL_VEC_SHUFFLE: &str = "vec.shuffle";
pub const LL_VEC_EQ: &str = "vec.eq";
pub const LL_VEC_LT: &str = "vec.lt";
pub const LL_VEC_GT: &str = "vec.gt";
pub const LL_VEC_MOVEMASK: &str = "vec.movemask";
pub const LL_VEC_EQ_MOVEMASK: &str = "vec.eq.movemask";
pub const LL_VEC_MOVEMASK_PACKED: &str = "vec.movemask.packed";
pub const LL_VEC_EXTRACT: &str = "vec.extract";
pub const LL_VEC_INSERT: &str = "vec.insert";
pub const LL_VEC_CONVERT: &str = "vec.convert";
pub const LL_VEC_SATURATE: &str = "vec.saturate";
pub const LL_VEC_REINTERPRET: &str = "vec.reinterpret";
pub const LL_VEC_PERMUTE: &str = "vec.permute";
pub const LL_VEC_LANE_MIN: &str = "vec.lane.min";
pub const LL_VEC_LANE_MAX: &str = "vec.lane.max";
pub const LL_VEC_ABS: &str = "vec.abs";
pub const LL_VEC_SQRT: &str = "vec.sqrt";
pub const LL_VEC_FLOOR: &str = "vec.floor";
pub const LL_VEC_CEIL: &str = "vec.ceil";
pub const LL_VEC_TRUNC: &str = "vec.trunc";
pub const LL_VEC_ROUND: &str = "vec.round";
pub const LL_VEC_ADD_SATURATING: &str = "vec.add.sat";
pub const LL_VEC_SUB_SATURATING: &str = "vec.sub.sat";
/// `mulHigh`: the double-width operands, their product, and the high half.
pub const LL_VEC_MUL_HIGH_WIDE: &str = "vec.mulhigh.wide";
pub const LL_VEC_MUL_HIGH: &str = "vec.mulhigh";
/// `dotPairs`: the widened products, their even and odd lanes, the sums.
pub const LL_VEC_DOT_PAIRS_WIDE: &str = "vec.dotpairs.wide";
pub const LL_VEC_DOT_PAIRS_EVEN: &str = "vec.dotpairs.even";
pub const LL_VEC_DOT_PAIRS_ODD: &str = "vec.dotpairs.odd";
pub const LL_VEC_DOT_PAIRS: &str = "vec.dotpairs";
pub const LL_VEC_LEADING_ZEROS: &str = "vec.ctlz";
pub const LL_VEC_POPCOUNT: &str = "vec.ctpop";
pub const LL_VEC_STORE_COMPRESSED_MASK: &str = "vec.compress.mask";
