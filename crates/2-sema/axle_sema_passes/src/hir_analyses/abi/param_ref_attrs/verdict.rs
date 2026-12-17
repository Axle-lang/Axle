//! What the body walk concludes about one pointer parameter's three claims.
//!
//! Entry: what the access and capture walks learned about the parameter and what
//! its type and passing say. Exit: a [`RefClaims`], one claim per attribute. The
//! stamp ([`RefClaims::abi_attrs`]) and the journal line are read from the same
//! value, so the two cannot disagree about a parameter.
//!
//! A wrong bit is a silent miscompile (a deleted store, a dropped load, a reused
//! live allocation), so every unmodelled use lands on the refusing side. A `mut`
//! parameter says the callee *may* write the caller's value, and the walk sees a
//! write only through a projection: a whole-value store `p = v` or a hand-over to
//! another by-address callee writes it too. So the pointee claims are withheld
//! from it; what the walk proves of the pointer itself, that no copy of it
//! outlives the call, still stands.
//!
//! A read-only address is a different pointer: storage nothing writes for the
//! call (a copy made for it, or the caller's own incoming copy passed on),
//! which `param_passing` handed over only after proving the body never writes
//! the struct or takes its address. A bare use of the parameter is a load of
//! the whole value, which the escape verdict reads as a leak of a pointer, so
//! the claim there rests on the write walk alone.

use axle_hir_core::ids::FunctionId;
use axle_hir_core::verdict::{ParamAbiAttrs, ParamPassing};

use axle_sema_facts::ownership::param::capture::CaptureChannel;

/// What is known about one parameter when its claims are weighed.
#[derive(Debug, Clone, Copy)]
pub(super) struct ParamUse {
    /// How the argument reaches the callee.
    pub(super) passing: ParamPassing,
    /// Whether the parameter lowers to an LLVM pointer.
    pub(super) is_pointer: bool,
    /// The channel the pointer first left the body through, if it did.
    pub(super) kept_by: Option<CaptureChannel>,
    /// Whether a write roots at the parameter.
    pub(super) written: bool,
    /// Whether the body reads through the parameter.
    pub(super) read: bool,
    /// Whether the type is a dynamic array, whose bounds guard reads a header.
    pub(super) dynamic_array: bool,
    /// Whether the type is a reference shape whose capture can be proven absent.
    pub(super) escapable_ref: bool,
}

/// The premise a claim lacked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Lack {
    /// The parameter is `mut`.
    PassedMutable,
    /// A write roots at the parameter.
    WrittenInBody,
    /// The body reads through the parameter, or writes deeper than a direct store.
    ReadInBody,
    /// A copy of the pointer outlives the call, through the channel named.
    Retained(CaptureChannel),
    /// A dynamic array: its bounds guard loads the length header.
    DynamicArray,
    /// An array, function value, future or raw pointer.
    TypeHasNoCaptureGuarantee,
}

/// One attribute's conclusion, for an attribute that is about the parameter.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Claim {
    /// The attribute holds.
    Held,
    /// The attribute was weighed and a premise was missing.
    Lacks(Lack),
}

/// The three attributes of one parameter; `None` marks an attribute that is not
/// about it, which is stamped false and filed for nowhere.
#[derive(Debug, Clone, Copy)]
pub(super) struct RefClaims {
    /// No write reaches the pointee and no copy of the pointer is kept.
    pub(super) readonly: Option<Claim>,
    /// Writes only, no read of the pointee, no copy kept.
    pub(super) writeonly: Option<Claim>,
    /// No copy of the pointer outlives the call.
    pub(super) nocapture: Option<Claim>,
}

impl RefClaims {
    /// `base` with the three pointer-claim bits this verdict decides.
    pub(super) fn abi_attrs(&self, base: ParamAbiAttrs) -> ParamAbiAttrs {
        ParamAbiAttrs {
            readonly: self.readonly == Some(Claim::Held),
            writeonly: self.writeonly == Some(Claim::Held),
            nocapture: self.nocapture == Some(Claim::Held),
            ..base
        }
    }
}

impl ParamUse {
    /// The three claims of this parameter.
    pub(super) fn claims(&self) -> RefClaims {
        match self.is_pointer {
            true => RefClaims {
                readonly: Some(self.readonly()),
                writeonly: self.writeonly(),
                nocapture: Some(self.nocapture()),
            },
            false => RefClaims {
                readonly: None,
                writeonly: None,
                nocapture: None,
            },
        }
    }

    fn readonly(&self) -> Claim {
        match self.passing {
            ParamPassing::ByAddress => Claim::Lacks(Lack::PassedMutable),
            ParamPassing::ByReadOnlyAddress => match self.written {
                true => Claim::Lacks(Lack::WrittenInBody),
                false => Claim::Held,
            },
            ParamPassing::ByValue => match (self.written, self.kept_by) {
                (true, _) => Claim::Lacks(Lack::WrittenInBody),
                (false, Some(channel)) => Claim::Lacks(Lack::Retained(channel)),
                (false, None) => Claim::Held,
            },
        }
    }

    /// Only a pointer passed by value that the body writes is asked: a parameter
    /// never written is `readonly`'s question, not this one's.
    fn writeonly(&self) -> Option<Claim> {
        let is_candidate = self.passing == ParamPassing::ByValue && self.written;
        if !is_candidate {
            return None;
        }
        if self.read {
            return Some(Claim::Lacks(Lack::ReadInBody));
        }
        if let Some(channel) = self.kept_by {
            return Some(Claim::Lacks(Lack::Retained(channel)));
        }
        match self.dynamic_array {
            true => Some(Claim::Lacks(Lack::DynamicArray)),
            false => Some(Claim::Held),
        }
    }

    fn nocapture(&self) -> Claim {
        if !self.escapable_ref {
            return Claim::Lacks(Lack::TypeHasNoCaptureGuarantee);
        }
        match self.kept_by {
            Some(channel) => Claim::Lacks(Lack::Retained(channel)),
            None => Claim::Held,
        }
    }
}

/// Where the claims were reached: the function and the parameter.
#[derive(Debug, Clone, Copy)]
pub(super) struct ParamSite<'a> {
    /// The function the parameter belongs to.
    pub(super) function: FunctionId,
    /// Its name, for the line's detail.
    pub(super) function_name: &'a str,
    /// The parameter's name.
    pub(super) parameter: &'a str,
}
