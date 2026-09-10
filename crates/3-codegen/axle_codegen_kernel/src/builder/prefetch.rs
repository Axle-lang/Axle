//! `llvm.prefetch` — the one intrinsic whose arguments are a closed domain.
//!
//! # Why this is a kernel concern and not three integers at the call site
//!
//! `void @llvm.prefetch(ptr, i32 rw, i32 locality, i32 cachetype)` takes three
//! `immarg` operands, and each has a **closed** set of legal values:
//!
//! | operand | domain | meaning |
//! |---|---|---|
//! | `rw` | `0`, `1` | the line will be read / written |
//! | `locality` | `0`..=`3` | keep it nowhere … keep it in every level |
//! | `cachetype` | `0`, `1` | instruction cache / data cache |
//!
//! Nothing in Rust's type system stops a caller passing `7` for the locality.
//! LLVM builds the call, and the module fails verification at the end of the
//! compilation with no source position and nothing naming the operand — the
//! same shape of failure a mis-declared container's fused call produced before
//! `upsert_idiom` learned to check the signatures it emits.
//!
//! So the domain is a type, and the struct's fields are private: the only two
//! ways in are [`PrefetchSpec::try_new`], which takes the integers a HIR node
//! would carry and refuses an out-of-domain one as an [`IrError::Shape`](crate::ir::IrError::Shape) the
//! caller propagates like any other, and [`PrefetchSpec::read_data`], which
//! takes the domain already spelled as types and so has nothing to refuse.
//! Either way, a back-end holding a `PrefetchSpec` holds a proof that the three
//! operands are legal and cannot spell them wrong on the way to the call.
//!
//! # What stays with the back-end
//!
//! The declaration, as with every other intrinsic here: it is module state, and
//! the guard against two sites declaring one name with two signatures already
//! lives in [`get_or_declare_fn`](crate::module::get_or_declare_fn).

use inkwell::types::{BasicMetadataTypeEnum, FunctionType};
use inkwell::values::{FunctionValue, PointerValue};

use super::CallArgs;
use super::{FnBuilder, IrError, IrResult};

/// Whether the prefetched line is going to be read or written.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PrefetchRw {
    /// The line will be read.
    Read,
    /// The line will be written, so it is fetched for ownership.
    Write,
}

/// How long the line is worth keeping — LLVM's `locality`, 0 to 3.
///
/// The two ends are the ones with a use: `None` is a streaming access whose
/// line is dead after one touch, and `High` is a line several later accesses
/// will want. The middle two exist because the operand admits them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PrefetchLocality {
    /// Do not keep the line in any cache level.
    None,
    /// Keep it in the last level only.
    Low,
    /// Keep it in the last two levels.
    Moderate,
    /// Keep it in every level.
    High,
}

/// Which cache the prefetch targets.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PrefetchCache {
    /// The instruction cache.
    Instruction,
    /// The data cache — every prefetch a data access emits.
    Data,
}

/// The three `immarg` operands of `llvm.prefetch`, proven in domain.
///
/// The fields are private and the two constructors ([`Self::try_new`] from
/// integers, [`Self::read_data`] from the typed domain) can produce nothing
/// out of range, so holding one is the proof.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PrefetchSpec {
    rw: PrefetchRw,
    locality: PrefetchLocality,
    cache: PrefetchCache,
}

impl PrefetchSpec {
    /// Build a spec from the raw operand values, refusing anything the
    /// intrinsic does not accept.
    ///
    /// The raw form is the one that matters: a caller that already holds the
    /// typed enums cannot be wrong, and a caller reading a stamped decision off
    /// the HIR holds integers. This is the boundary between the two.
    ///
    /// # Errors
    /// [`IrError::Shape`](crate::ir::IrError::Shape) naming the operand and the value, when `rw` is not
    /// `0`/`1`, `locality` is not `0`..=`3`, or `cache` is not `0`/`1`.
    pub fn try_new(rw: u32, locality: u32, cache: u32) -> IrResult<Self> {
        let rw = match rw {
            0 => PrefetchRw::Read,
            1 => PrefetchRw::Write,
            other => {
                return Err(IrError::shape_detail(
                    "llvm.prefetch rw operand is 0 (read) or 1 (write)",
                    format!("got {other}"),
                ))
            }
        };
        let locality = match locality {
            0 => PrefetchLocality::None,
            1 => PrefetchLocality::Low,
            2 => PrefetchLocality::Moderate,
            3 => PrefetchLocality::High,
            other => {
                return Err(IrError::shape_detail(
                    "llvm.prefetch locality operand is 0..=3",
                    format!("got {other}"),
                ))
            }
        };
        let cache = match cache {
            0 => PrefetchCache::Instruction,
            1 => PrefetchCache::Data,
            other => {
                return Err(IrError::shape_detail(
                    "llvm.prefetch cache-type operand is 0 (instruction) or 1 (data)",
                    format!("got {other}"),
                ))
            }
        };
        Ok(Self {
            rw,
            locality,
            cache,
        })
    }

    /// A read into the data cache at the given locality — the shape every
    /// gather prefetch takes.
    pub fn read_data(locality: PrefetchLocality) -> Self {
        Self {
            rw: PrefetchRw::Read,
            locality,
            cache: PrefetchCache::Data,
        }
    }

    /// The three operands as LLVM wants them.
    fn operands(self) -> (u64, u64, u64) {
        let rw = match self.rw {
            PrefetchRw::Read => 0,
            PrefetchRw::Write => 1,
        };
        let locality = match self.locality {
            PrefetchLocality::None => 0,
            PrefetchLocality::Low => 1,
            PrefetchLocality::Moderate => 2,
            PrefetchLocality::High => 3,
        };
        let cache = match self.cache {
            PrefetchCache::Instruction => 0,
            PrefetchCache::Data => 1,
        };
        (rw, locality, cache)
    }
}

impl<'ctx> FnBuilder<'ctx, '_> {
    /// The signature `llvm.prefetch` is declared with: `void(ptr, i32, i32, i32)`.
    ///
    /// Built here rather than at the declaration site so the registry's
    /// signature guard compares one shape against itself.
    pub fn prefetch_intrinsic_type(&self) -> FunctionType<'ctx> {
        let ptr = self.ctx.ptr_type(inkwell::AddressSpace::default());
        let i32t = self.ctx.i32_type();
        let args: [BasicMetadataTypeEnum<'ctx>; 4] =
            [ptr.into(), i32t.into(), i32t.into(), i32t.into()];
        self.ctx.void_type().fn_type(&args, false)
    }

    /// Emit a prefetch of `addr`.
    ///
    /// The spec carries the proof that the three `immarg` operands are legal,
    /// so nothing here can build a call LLVM will reject at verification time.
    ///
    /// # Errors
    /// Whatever the underlying call emission reports — a terminated block, most
    /// commonly.
    pub fn prefetch(
        &self,
        intrinsic: FunctionValue<'ctx>,
        addr: PointerValue<'ctx>,
        spec: PrefetchSpec,
    ) -> IrResult<()> {
        let (rw, locality, cache) = spec.operands();
        let i32t = self.ctx.i32_type();
        // A prefetch answers nothing, so the call takes no name: naming a void
        // call is what makes LLVM append `.N` suffixes to an unused value.
        let args = CallArgs::new()
            .and(addr)
            .and(i32t.const_int(rw, false))
            .and(i32t.const_int(locality, false))
            .and(i32t.const_int(cache, false));
        self.call(intrinsic, &args, "")?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The valid domain, exhaustively — the non-vacuity half of every refusal
    /// below. A guard that refused everything would fail here first.
    #[test]
    fn test_prefetch_spec_accepts_every_legal_operand() {
        for rw in 0..=1 {
            for locality in 0..=3 {
                for cache in 0..=1 {
                    assert!(
                        PrefetchSpec::try_new(rw, locality, cache).is_ok(),
                        "({rw}, {locality}, {cache}) is a legal llvm.prefetch operand triple"
                    );
                }
            }
        }
    }

    /// `rw` is a two-valued operand, and `2` is the first value past it.
    #[test]
    fn test_prefetch_spec_refuses_an_out_of_domain_rw() {
        let err = PrefetchSpec::try_new(2, 1, 1).expect_err("rw is 0 or 1");
        let msg = format!("{err:?}");
        assert!(msg.contains("rw"), "the operand must be named: {msg}");
        assert!(msg.contains('2'), "the value must be named: {msg}");
    }

    /// Locality runs 0..=3; `4` is the first value past it, and the one a
    /// caller reaches by counting cache levels rather than reading the spec.
    #[test]
    fn test_prefetch_spec_refuses_an_out_of_domain_locality() {
        let err = PrefetchSpec::try_new(0, 4, 1).expect_err("locality is 0..=3");
        let msg = format!("{err:?}");
        assert!(msg.contains("locality"), "got {msg}");
        assert!(msg.contains('4'), "got {msg}");
    }

    /// And the cache type.
    #[test]
    fn test_prefetch_spec_refuses_an_out_of_domain_cache_type() {
        let err = PrefetchSpec::try_new(0, 1, 9).expect_err("cache type is 0 or 1");
        assert!(format!("{err:?}").contains("cache-type"));
    }

    /// A large value is refused like a small one — the check is a domain, not a
    /// truncation, so `u32::MAX` must not wrap into a legal operand.
    #[test]
    fn test_prefetch_spec_refuses_a_huge_operand() {
        assert!(PrefetchSpec::try_new(u32::MAX, 1, 1).is_err());
        assert!(PrefetchSpec::try_new(0, u32::MAX, 1).is_err());
        assert!(PrefetchSpec::try_new(0, 1, u32::MAX).is_err());
    }

    /// The operands come back out as they went in, so a spec built from a
    /// stamped decision emits that decision and not a default.
    #[test]
    fn test_prefetch_spec_round_trips_its_operands() {
        for rw in 0..=1 {
            for locality in 0..=3 {
                for cache in 0..=1 {
                    let spec = PrefetchSpec::try_new(rw, locality, cache).expect("legal");
                    assert_eq!(
                        spec.operands(),
                        (rw as u64, locality as u64, cache as u64),
                        "({rw}, {locality}, {cache}) must survive the round trip"
                    );
                }
            }
        }
    }

    /// The convenience constructor is the read-into-data-cache triple, which is
    /// what every gather prefetch wants.
    #[test]
    fn test_read_data_is_the_gather_shape() {
        let spec = PrefetchSpec::read_data(PrefetchLocality::Low);
        assert_eq!(spec.operands(), (0, 1, 1));
    }
}
