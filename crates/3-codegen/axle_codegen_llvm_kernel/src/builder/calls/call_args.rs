//! [`CallArgs`] and [`FnParams`] — a call's operands, and the signature they
//! imply.
//!
//! A back end that assembles a call by hand keeps two lists: the values it
//! passes, and the parameter types it declares the callee with. The second is
//! derivable from the first — every LLVM value carries its type — so keeping
//! both is one fact written twice, and the two can disagree. The failure is not
//! loud: a declaration built from the wrong list is still a valid declaration,
//! and what LLVM eventually refuses is a call against it, several layers from
//! the site that mis-typed the argument.
//!
//! [`CallArgs`] holds the values alone and answers the type question from them.
//! The mismatch stops being a bug and starts being unspellable, and the two
//! `BasicMetadata*Enum` spellings — inkwell's words for "thing in an argument
//! position", which name nothing in the language being compiled — stay in this
//! crate.
//!
//! [`FnParams`] is the other half, for a signature with no values yet: a
//! function this module is about to *define*, where the parameter types come
//! from the front end and there is nothing to derive them from.

use inkwell::types::{BasicMetadataTypeEnum, BasicType};
use inkwell::values::BasicMetadataValueEnum;

use super::signature::{shaped_fn_type, ShapedReturn};
use crate::builder::operand_guard::CALL_MISMATCH;
use crate::builder::sealed::Wraps;
use crate::builder::types::repr::use_site_spelling;
use crate::builder::{FnRepr, Function, Pointer, Repr, Types, Value};
use crate::builder::{IrError, IrResult};

/// An argument was read back at a kind it does not hold.
const ARG_KIND: &str = "CallArgs: the argument at this position is not of that kind";

/// A metadata operand carries no type a signature can declare.
const ARG_IS_METADATA: &str = "CallArgs: a metadata operand has no parameter type";

/// The ordered operands of one call.
///
/// Built by pushing values in argument order; the parameter types come from the
/// values whenever a signature is needed. Nothing here is LLVM-position-aware —
/// emitting the call is [`FnBuilder::call`](crate::ir::FnBuilder::call)'s.
#[derive(Debug, Clone, Default)]
pub struct CallArgs<'ctx> {
    values: Vec<BasicMetadataValueEnum<'ctx>>,
}

impl<'ctx> CallArgs<'ctx> {
    /// An empty argument list.
    #[must_use]
    pub fn new() -> Self {
        Self { values: Vec::new() }
    }

    /// An empty list sized for `n` arguments.
    #[must_use]
    pub fn with_capacity(n: usize) -> Self {
        Self {
            values: Vec::with_capacity(n),
        }
    }

    /// Append one argument.
    pub fn push(&mut self, value: impl Into<Value<'ctx>>) {
        self.values.push(value.into().llvm().into());
    }

    /// Append one argument, fluently — for the call sites that read as a list.
    #[must_use]
    pub fn and(mut self, value: impl Into<Value<'ctx>>) -> Self {
        self.push(value);
        self
    }

    /// Append every value of `values`, in order.
    pub fn extend(&mut self, values: impl IntoIterator<Item = Value<'ctx>>) {
        self.values.extend(
            values
                .into_iter()
                .map(|v| BasicMetadataValueEnum::from(v.llvm())),
        );
    }

    /// How many arguments.
    #[must_use]
    pub fn len(&self) -> usize {
        self.values.len()
    }

    /// Whether the call takes none.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.values.is_empty()
    }

    /// The argument at `index`, read as a pointer.
    ///
    /// The one shape a caller reads back rather than writes: a method's
    /// receiver, which the call already holds and a dispatch needs to address.
    ///
    /// # Errors
    /// [`IrError::Shape`] when there is no such argument, or it is not a
    /// pointer — the caller states which it expected, and a mismatch is a
    /// sema↔codegen drift rather than something to paper over.
    pub fn ptr_at(&self, index: usize) -> IrResult<Pointer<'ctx>> {
        match self.values.get(index) {
            Some(BasicMetadataValueEnum::PointerValue(p)) => Ok(Pointer::wrap(*p)),
            _ => Err(IrError::shape_detail(
                ARG_KIND,
                format!("argument {index} is not a pointer"),
            )),
        }
    }

    /// The argument at `index` when it is an integer constant, else `None`.
    ///
    /// A question, not a claim: a caller asks whether a length was known at
    /// build time, and `None` means "not a constant" rather than an error.
    #[must_use]
    pub fn const_int_at(&self, index: usize) -> Option<u64> {
        match self.values.get(index) {
            Some(BasicMetadataValueEnum::IntValue(v)) => v.get_zero_extended_constant(),
            _ => None,
        }
    }

    /// The parameter types these arguments imply — derived on the spot, never
    /// stored, which is what keeps them from drifting off the values.
    ///
    /// Private: the three signature doors and [`Self::mismatch_against`] are
    /// how a caller reaches this answer, and a fourth way in would be a way to
    /// hold the types apart from the values again.
    ///
    /// Refuses a metadata operand, which is an argument LLVM accepts at a call
    /// and which no signature can declare a parameter for. Nothing in the
    /// language lowers to one.
    fn param_types(&self) -> IrResult<Vec<BasicMetadataTypeEnum<'ctx>>> {
        self.values.iter().map(param_type_of).collect()
    }

    /// The signature of a callee taking these arguments and answering `ret`.
    ///
    /// # Errors
    /// See [`Self::fn_type`].
    pub fn fn_type(&self, ret: impl Into<Repr<'ctx>>) -> IrResult<FnRepr<'ctx>> {
        Ok(FnRepr::wrap(
            ret.into().llvm().fn_type(&self.param_types()?, false),
        ))
    }

    /// The signature of a callee taking these arguments and answering nothing.
    ///
    /// # Errors
    /// See [`Self::fn_type`].
    pub fn fn_type_void(&self, types: Types<'ctx>) -> IrResult<FnRepr<'ctx>> {
        Ok(FnRepr::wrap(
            types
                .context()
                .void_type()
                .fn_type(&self.param_types()?, false),
        ))
    }

    /// The signature of an uncatalogued runtime symbol taking these arguments —
    /// see [`ShapedReturn`].
    ///
    /// # Errors
    /// See [`Self::fn_type`].
    pub fn shaped_fn_type(&self, types: Types<'ctx>, ret: ShapedReturn) -> IrResult<FnRepr<'ctx>> {
        Ok(shaped_fn_type(types, &self.param_types()?, ret))
    }

    /// The first way these arguments do not fit `callee`, or `None` when they
    /// do.
    ///
    /// The check a builder that derived the signature *from* the arguments
    /// could never make: any set of them agreed with itself. It is worth making
    /// only against a declaration that came from somewhere else — a catalogue
    /// row, an earlier site — which is exactly when a wrong width is a real
    /// disagreement rather than a tautology.
    ///
    /// # Errors
    /// See [`Self::fn_type`].
    #[must_use = "a verdict nobody reads is a call nobody checked"]
    pub fn mismatch_against(&self, callee: Function<'ctx>) -> IrResult<Option<ArgMismatch>> {
        let declared = callee.llvm().get_type().get_param_types();
        let given = self.param_types()?;
        if declared.len() != given.len() {
            return Ok(Some(ArgMismatch::Count {
                declared: declared.len(),
                given: given.len(),
            }));
        }
        for (index, (want, got)) in declared.iter().zip(given.iter()).enumerate() {
            if want != got {
                return Ok(Some(ArgMismatch::Type {
                    index,
                    declared: llvm_spelling(want),
                    given: llvm_spelling(got),
                }));
            }
        }
        Ok(None)
    }

    /// Refuse these arguments unless they are what `callee` declares.
    ///
    /// The refusing form of [`Self::mismatch_against`], for a door that has to
    /// know the call is sound before it emits what the call would follow.
    ///
    /// # Errors
    /// [`IrError::Shape`] naming the first disagreement.
    pub(in crate::builder) fn require_match(&self, callee: Function<'ctx>) -> IrResult<()> {
        match self.mismatch_against(callee)? {
            None => Ok(()),
            Some(mismatch) => Err(IrError::shape_detail(
                CALL_MISMATCH,
                format!("{mismatch:?}"),
            )),
        }
    }

    /// The operands, for the one place that emits the call.
    pub(crate) fn values(&self) -> &[BasicMetadataValueEnum<'ctx>] {
        &self.values
    }
}

/// The parameter types of a function being **declared**, with no values to
/// derive them from.
///
/// [`CallArgs`] is the door wherever the arguments exist; this is the door for
/// a signature that precedes them — a body about to be emitted, a trampoline
/// whose parameters mirror another function's.
#[derive(Debug, Clone, Default)]
pub struct FnParams<'ctx> {
    types: Vec<BasicMetadataTypeEnum<'ctx>>,
}

impl<'ctx> FnParams<'ctx> {
    /// No parameters.
    #[must_use]
    pub fn new() -> Self {
        Self { types: Vec::new() }
    }

    /// Room for `n` parameters.
    #[must_use]
    pub fn with_capacity(n: usize) -> Self {
        Self {
            types: Vec::with_capacity(n),
        }
    }

    /// Append one parameter type.
    pub fn push(&mut self, ty: impl Into<Repr<'ctx>>) {
        self.types.push(ty.into().llvm().into());
    }

    /// Append one parameter type, fluently.
    #[must_use]
    pub fn and(mut self, ty: impl Into<Repr<'ctx>>) -> Self {
        self.push(ty);
        self
    }

    /// How many parameters.
    #[must_use]
    pub fn len(&self) -> usize {
        self.types.len()
    }

    /// Whether the function takes none.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.types.is_empty()
    }

    /// The signature answering `ret`.
    ///
    /// Takes the return representation at whatever kind the caller holds it,
    /// which is what keeps a `Repr::from(...)` off every declaration site.
    #[must_use]
    pub fn fn_type(&self, ret: impl Into<Repr<'ctx>>) -> FnRepr<'ctx> {
        FnRepr::wrap(ret.into().llvm().fn_type(&self.types, false))
    }

    /// The signature answering nothing.
    #[must_use]
    pub fn fn_type_void(&self, types: Types<'ctx>) -> FnRepr<'ctx> {
        FnRepr::wrap(types.context().void_type().fn_type(&self.types, false))
    }
}

/// How a call's arguments fail to fit the callee, when they do.
///
/// Data, not a message: which argument and what the two sides say is the
/// kernel's to find, and the sentence a user reads is the back end's to write.
/// The types are rendered as LLVM spells them — `i64`, `ptr` — so
/// the sentence names what the reader will see in the IR.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ArgMismatch {
    /// The callee takes a different number of arguments.
    Count {
        /// What the callee's declaration says.
        declared: usize,
        /// What the call passes.
        given: usize,
    },
    /// One argument is of a type the callee does not take there.
    Type {
        /// Which argument, counting from zero.
        index: usize,
        /// The parameter type the callee declares at that position.
        declared: String,
        /// The type of the value passed.
        given: String,
    },
}

/// An LLVM type as it reads in the IR.
fn llvm_spelling(ty: &BasicMetadataTypeEnum<'_>) -> String {
    use_site_spelling(&ty.to_string()).to_string()
}

/// The parameter type one argument implies.
///
/// Exhaustive over the operand kinds, deliberately: a new one must break this
/// match rather than fall through to a type that happens to compile.
fn param_type_of<'ctx>(
    value: &BasicMetadataValueEnum<'ctx>,
) -> IrResult<BasicMetadataTypeEnum<'ctx>> {
    Ok(match value {
        BasicMetadataValueEnum::ArrayValue(v) => v.get_type().into(),
        BasicMetadataValueEnum::IntValue(v) => v.get_type().into(),
        BasicMetadataValueEnum::FloatValue(v) => v.get_type().into(),
        BasicMetadataValueEnum::PointerValue(v) => v.get_type().into(),
        BasicMetadataValueEnum::StructValue(v) => v.get_type().into(),
        BasicMetadataValueEnum::VectorValue(v) => v.get_type().into(),
        BasicMetadataValueEnum::ScalableVectorValue(v) => v.get_type().into(),
        BasicMetadataValueEnum::MetadataValue(_) => return Err(IrError::shape(ARG_IS_METADATA)),
    })
}
