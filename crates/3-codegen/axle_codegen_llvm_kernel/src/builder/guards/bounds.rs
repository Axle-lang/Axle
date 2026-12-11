//! The index guard, and the evidence it produces.
//!
//! Apart from [`crate::builder::mem::gep`] because it needs none of that module's `unsafe`:
//! `gep` computes addresses, this one *constrains an index* so an address may
//! be computed with an `inbounds` claim.

use crate::builder::refusal::TERMINATED_COND_BR;
use crate::builder::sealed::Wraps;
use crate::builder::Cond;
use crate::builder::{
    Block, CallArgs, FnBuilder, Function, Instruction, Int, IntCmp, IrResult, OrderRel,
};

/// Who stands behind an [`InBounds`] claim.
///
/// The three are different strengths of evidence and must stay tellable apart:
/// only the first two were established by the kernel, the third is the
/// caller's word.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProofOrigin {
    /// The kernel emitted the compare and the abort path that make an
    /// out-of-range index unreachable (or saw the compare fold to constant
    /// false). It proves the index against the *length that guard was given*.
    Guarded,
    /// The kernel compared a constant index with a constant length itself.
    ConstChecked,
    /// The caller asserted the claim ([`InBounds::assume_static`]): a bound
    /// proven before emission, or an author's `unsafe` signature.
    Asserted,
}

/// Evidence that an index has been constrained to its allocation.
///
/// What the claim covers is an index against a length: it is about the index
/// the minting call received and nothing the kernel could check ties that
/// length to the allocation the address is later formed over — the kernel sees
/// SSA values, not allocation extents. [`ProofOrigin`] says who vouches.
///
/// `inbounds` is a promise to LLVM, not a description: claim it on an index
/// that can run past the allocation and the optimiser may fold against the
/// claim, deleting a later bounds check and turning a clean trap into a wrong
/// read. The claim is therefore a value nothing can forge.
///
/// [`FnBuilder::guard_index`] mints one by *emitting* the comparison and the
/// branch that make an out-of-range index unreachable;
/// [`InBounds::assume_static`] is the other door, for an index a compile-time
/// bound already settles, named so every unproven claim is one grep and
/// carries its reason at the site.
#[derive(Debug, Clone, Copy)]
pub struct InBounds<'ctx> {
    /// Why the index is in range, for the reader who finds this call.
    reason: &'static str,
    /// Who established the claim.
    origin: ProofOrigin,
    /// The index this evidence is *about*.
    ///
    /// [`FnBuilder::guard_condition`] mints one for **any** guarded condition,
    /// the narrowing window guard's integer range check among them, so a token
    /// with no identity could travel to an unrelated element address and claim
    /// a bound nothing established. [`FnBuilder::element_addr`] refuses a
    /// mismatch.
    index: Int<'ctx>,
}

/// Whether an index carries the evidence `inbounds` demands.
///
/// The absence of a proof is a **value**, not a caller-written excuse and not a
/// silent default: it routes [`FnBuilder::element_addr`] to the GEP that makes
/// no claim.
///
/// `element_gep` is crate-private, so an unbacked *indexed* `inbounds` is
/// unrepresentable: no caller reaches an element address without an
/// [`InBounds`] this module minted.
///
/// [`FnBuilder::byte_gep`] is the other family and stays `unsafe`: a byte step
/// at a runtime offset has no bound to compare against, so there is no proof to
/// mint. The header walk built on it needs no `unsafe` —
/// [`FnBuilder::header_slot`](crate::ir::FnBuilder::header_slot) checks both
/// ends of the slot against the declared header.
///
/// The shape mirrors `axle_sema_kernel`'s `Claim::Unproven`: an arm a consumer
/// must handle.
pub enum IndexProof<'ctx> {
    /// The index was constrained. `getelementptr inbounds`.
    Bounded(InBounds<'ctx>),
    /// Nothing bounds this index. The address is still formed — the program
    /// addresses it — but the promise is not made, so the optimiser may not
    /// fold against a range nobody established. `because` says why there is no
    /// proof, at the site that knows.
    Unbounded { because: &'static str },
}

impl<'ctx> InBounds<'ctx> {
    /// Claim `index` is in range on the strength of a bound proven before
    /// emission — a stamped element count, a length sema proved against.
    ///
    /// The runtime guard is the other constructor and it proves what it claims;
    /// this one asserts on the caller's behalf. `reason` says on what, and the
    /// constructor is separate so every asserted claim is one grep. What it may
    /// **not** be used for is an index nothing bounds: that is
    /// [`IndexProof::Unbounded`], which routes elsewhere.
    pub fn assume_static(index: Int<'ctx>, reason: &'static str) -> Self {
        Self {
            reason,
            index,
            origin: ProofOrigin::Asserted,
        }
    }

    /// The kernel's own door: a constant index against a constant length, with
    /// `index < len` **checked here** rather than asserted by the caller.
    ///
    /// `None` when the index is not in range, or when either operand is not a
    /// constant — a refusal, not a claim, so a caller that cannot satisfy it
    /// has to reach for [`IndexProof::Unbounded`] and take the honest GEP.
    #[must_use = "`None` means no proof was made, so the access stays checked"]
    pub fn from_const_bound(index: Int<'ctx>, len: u64) -> Option<Self> {
        let k = index.llvm().get_zero_extended_constant()?;
        (k < len).then_some(Self {
            reason: "a constant index the kernel checked against a constant length",
            index,
            origin: ProofOrigin::ConstChecked,
        })
    }

    /// What the claim rests on.
    pub fn reason(self) -> &'static str {
        self.reason
    }

    /// The index this evidence is about.
    pub fn index(self) -> Int<'ctx> {
        self.index
    }

    /// Who established the claim.
    pub fn origin(self) -> ProofOrigin {
        self.origin
    }
}

/// What the abort block calls when the index is out of range.
///
/// A function and its arguments rather than a closure: the abort is one call
/// and an `unreachable`, and taking it as data keeps this module free of the
/// caller's error type.
pub struct GuardAbort<'ctx, 'a> {
    /// The function the abort block calls.
    pub panic_fn: Function<'ctx>,
    /// Its arguments — typically the offending index and the length.
    pub args: &'a CallArgs<'ctx>,
}

/// The two blocks a guard's split names.
///
/// Separate from [`GuardLabels`] because [`FnBuilder::guard_split`] emits
/// neither a compare nor a call: fields it would silently ignore name nothing.
#[derive(Clone, Copy)]
pub struct SplitLabels<'a> {
    /// The block the cold path branches to. Whatever it ends in — an abort, an
    /// unwind, or an early `ret` — it is the side execution leaves through,
    /// which is all the split needs to know.
    pub abort_block: &'a str,
    /// The block execution continues in.
    pub ok_block: &'a str,
}

/// What a guard emitted: the claim it minted, and the branch it emitted to
/// mint it.
///
/// A named pair, because a `None` branch says what a tuple could not: the
/// compare folded to a constant false, so nothing was emitted.
pub struct GuardEmission<'ctx> {
    /// The in-bounds claim, which holds either way — a compare that cannot be
    /// true is a proof.
    pub proof: InBounds<'ctx>,
    /// The `cond_br`, for a caller with a branch-weight profile to attach.
    /// `None` when the compare folded and no branch exists.
    pub branch: Option<Instruction<'ctx>>,
}

/// The names the emitted guard carries — [`SplitLabels`] plus the compare and
/// the call [`FnBuilder::guard_condition`] also emits.
pub struct GuardLabels<'a> {
    /// Names the compare whose true value takes the abort path.
    pub compare: &'a str,
    /// The two blocks, composed rather than restated: a guard *is* a split
    /// plus a compare and a call.
    pub split: SplitLabels<'a>,
    /// Names the call inside the abort block.
    pub abort_call: &'a str,
}

impl<'ctx> FnBuilder<'ctx, '_> {
    /// Constrain `idx` to `[0, len)` and hand back the evidence.
    ///
    /// One **unsigned** compare covers both ends: a negative index
    /// sign-extended to the pointer width reads as a huge unsigned value and
    /// fails `uge` just as a too-large positive one does. The out-of-range path
    /// ends in `unreachable`, so on every path a caller can observe the index
    /// is in range — which is exactly what [`InBounds`] then lets it claim to
    /// LLVM.
    ///
    /// A condition that folds to a constant false guards nothing: emitting it
    /// costs two blocks, a branch and a call on a path no execution takes, and
    /// splits the block the caller was mid-way through. The evidence is handed
    /// back all the same, because a compare that cannot be true is a proof.
    ///
    /// The builder is left where execution continues. The returned branch is
    /// the caller's to annotate — a branch-weight profile is a decision about
    /// what is hot, which this module has no view on.
    pub fn guard_index(
        &self,
        idx: Int<'ctx>,
        len: Int<'ctx>,
        labels: GuardLabels<'_>,
        on_out_of_range: GuardAbort<'ctx, '_>,
    ) -> IrResult<GuardEmission<'ctx>> {
        // Unsigned is the guard's whole trick: a negative index read that way
        // is a huge value, so one compare catches both ends.
        let bad = self.int_compare(IntCmp::unsigned(OrderRel::Ge), idx, len, labels.compare)?;
        self.guard_condition(idx, bad, labels, on_out_of_range)
    }

    /// The same guard over a condition the caller computed: branch to an
    /// aborting block when `bad` holds, and continue where it does not.
    ///
    /// [`Self::guard_index`] is this with the one compare an index needs.
    ///
    /// A range check over a value's own width needs a different one — up to
    /// two compares against the target's bounds — and the skeleton either
    /// builds is the same: a cold block that calls and never returns, an ok
    /// block execution resumes in, and the evidence that on every path from
    /// here the condition was false.
    pub fn guard_condition(
        &self,
        about: Int<'ctx>,
        bad: Cond<'ctx>,
        labels: GuardLabels<'_>,
        on_out_of_range: GuardAbort<'ctx, '_>,
    ) -> IrResult<GuardEmission<'ctx>> {
        // Asked before the split: an abort call refused afterwards would leave
        // the two blocks and the branch behind it. A folded guard emits no
        // call, so it has none to refuse.
        if !bad.is_const_false() {
            on_out_of_range
                .args
                .require_match(on_out_of_range.panic_fn)?;
        }
        let Some(split) = self.guard_split(bad, &labels.split)? else {
            return Ok(GuardEmission {
                proof: InBounds {
                    reason: "the range compare folded to a constant false",
                    index: about,
                    origin: ProofOrigin::Guarded,
                },
                branch: None,
            });
        };
        self.call(
            on_out_of_range.panic_fn,
            on_out_of_range.args,
            labels.abort_call,
        )?;
        self.unreachable()?;
        Ok(GuardEmission {
            proof: InBounds {
                reason: "a runtime compare made the out-of-range path unreachable",
                index: about,
                origin: ProofOrigin::Guarded,
            },
            branch: Some(self.resume_after_guard(split)),
        })
    }

    /// The guard skeleton alone: fold a compare that cannot be true, else
    /// branch to a fresh abort block and leave the builder **inside it** for
    /// the caller to fill.
    ///
    /// [`Self::guard_condition`] is this plus the one call-and-`unreachable`
    /// an abort that takes its arguments as data needs. A caller whose abort
    /// body is not one call — it formats a message, or routes through its own
    /// runtime-call builder — takes this door instead, so the blocks, the
    /// branch and the constant fold have one implementation rather than a
    /// second one that drifts from it.
    ///
    /// `None` means the compare folded to a constant false: nothing was
    /// emitted and the builder is untouched, so the caller simply continues
    /// where it stood. Otherwise the returned [`GuardSplit`] is the receipt
    /// [`Self::resume_after_guard`] takes to move on to the ok path. The
    /// receipt names the ok block, which is what stops a caller *guessing* it
    /// — it is not a proof that the caller resumed, since binding it and
    /// never resuming compiles.
    pub fn guard_split(
        &self,
        bad: Cond<'ctx>,
        labels: &SplitLabels<'_>,
    ) -> IrResult<Option<GuardSplit<'ctx>>> {
        self.open_guard(bad, ColdPath::Open(labels.abort_block), labels.ok_block)
    }

    /// [`Self::guard_split`] whose cold path is **already built**: the compare
    /// branches to `reuse` and the builder moves straight to the ok block,
    /// because there is nothing left to fill.
    ///
    /// The caller takes the block from an earlier [`GuardSplit::abort`] when the
    /// two guards' cold paths are the same code — a site re-emitting what
    /// another site already emitted. It is the caller's to know that, and its
    /// to answer for: nothing here compares the two, so a block reused for a
    /// shape it was not built for is a wrong program with no diagnostic.
    ///
    /// `None` on the same constant-`false` fold as the splitting form.
    pub fn guard_split_reusing(
        &self,
        bad: Cond<'ctx>,
        reuse: Block<'ctx>,
        ok_block: &str,
    ) -> IrResult<Option<GuardSplit<'ctx>>> {
        self.open_guard(bad, ColdPath::Reuse(reuse), ok_block)
    }

    /// The one body of both splitting doors.
    fn open_guard(
        &self,
        bad: Cond<'ctx>,
        cold: ColdPath<'_, 'ctx>,
        ok_block: &str,
    ) -> IrResult<Option<GuardSplit<'ctx>>> {
        // A compare that cannot be true guards nothing: emitting it costs two
        // blocks, a branch and an abort on a path no execution takes, and
        // splits the block the caller was mid-way through.
        //
        // Only the constant *false* is folded. A constant true means the
        // caller computed a guard that always trips — a bug in the caller,
        // worth seeing in the IR rather than quietly reshaped.
        if bad.is_const_false() {
            return Ok(None);
        }
        // Asked before the blocks are appended: a branch refused afterwards
        // would leave them in the function, empty and unterminated.
        self.require_open_block(TERMINATED_COND_BR)?;
        let function = self.current_function()?;
        let abort = match cold {
            ColdPath::Open(label) => self.append_in(function, label),
            ColdPath::Reuse(block) => block,
        };
        let ok = self.append_in(function, ok_block);
        let branch = self.cond_br(bad, abort, ok)?;
        self.position(match cold {
            ColdPath::Open(_) => abort,
            ColdPath::Reuse(_) => ok,
        });
        Ok(Some(GuardSplit { branch, ok, abort }))
    }

    /// Leave the abort block for the path execution continues on, and hand
    /// back the branch that took it there.
    ///
    /// The branch is the caller's to annotate: how cold an abort path is, is a
    /// judgement about the program, which this module has no view on.
    pub fn resume_after_guard(&self, split: GuardSplit<'ctx>) -> Instruction<'ctx> {
        self.position(split.ok);
        split.branch
    }
}

/// Where a guard's cold path comes from.
enum ColdPath<'a, 'ctx> {
    /// A fresh block with this label, left for the caller to fill.
    Open(&'a str),
    /// A block built earlier, which the guard only branches to.
    Reuse(Block<'ctx>),
}

/// A guard that was emitted: its branch, and the block execution continues in.
///
/// Handed out by [`FnBuilder::guard_split`] and consumed by
/// [`FnBuilder::resume_after_guard`] — deliberately neither `Copy` nor
/// constructible from outside, so the ok path is reached through the one
/// function that knows which block it is.
#[must_use = "the guard leaves the builder in the abort block until it is resumed"]
pub struct GuardSplit<'ctx> {
    branch: Instruction<'ctx>,
    ok: Block<'ctx>,
    abort: Block<'ctx>,
}

impl<'ctx> GuardSplit<'ctx> {
    /// The cold block this guard opened — empty until the caller fills it, and
    /// the handle a later guard passes to
    /// [`FnBuilder::guard_split_reusing`] when the two cold paths are one.
    pub fn abort(&self) -> Block<'ctx> {
        self.abort
    }
}
