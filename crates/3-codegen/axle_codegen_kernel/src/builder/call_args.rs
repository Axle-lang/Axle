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

use inkwell::context::Context;
use inkwell::types::{BasicMetadataTypeEnum, BasicType, BasicTypeEnum, FunctionType};
use inkwell::values::{
    BasicMetadataValueEnum, BasicValueEnum, FunctionValue, IntValue, PointerValue,
};

use crate::builder::signature::{shaped_fn_type, ShapedReturn};
use crate::builder::{IrError, IrResult};

/// An argument was read back at a kind it does not hold.
const ARG_KIND: &str = "CallArgs: the argument at this position is not of that kind";

/// A metadata operand carries no type a signature can declare.
const ARG_IS_METADATA: &str = "CallArgs: a metadata operand has no parameter type";

/// The ordered operands of one call.
///
/// Built by pushing values in argument order; the parameter types come from the
/// values whenever a signature is needed. Nothing here is LLVM-position-aware —
/// emitting the call is [`FnBuilder::call`](crate::FnBuilder::call)'s.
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
    pub fn push(&mut self, value: impl Into<BasicMetadataValueEnum<'ctx>>) {
        self.values.push(value.into());
    }

    /// Append one argument, fluently — for the call sites that read as a list.
    #[must_use]
    pub fn and(mut self, value: impl Into<BasicMetadataValueEnum<'ctx>>) -> Self {
        self.push(value);
        self
    }

    /// Append every value of `values`, in order.
    pub fn extend(&mut self, values: impl IntoIterator<Item = BasicValueEnum<'ctx>>) {
        self.values
            .extend(values.into_iter().map(BasicMetadataValueEnum::from));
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
    pub fn ptr_at(&self, index: usize) -> IrResult<PointerValue<'ctx>> {
        match self.values.get(index) {
            Some(BasicMetadataValueEnum::PointerValue(p)) => Ok(*p),
            _ => Err(IrError::shape_detail(
                ARG_KIND,
                format!("argument {index} is not a pointer"),
            )),
        }
    }

    /// The argument at `index`, read as an integer.
    ///
    /// # Errors
    /// As [`Self::ptr_at`].
    pub fn int_at(&self, index: usize) -> IrResult<IntValue<'ctx>> {
        match self.values.get(index) {
            Some(BasicMetadataValueEnum::IntValue(v)) => Ok(*v),
            _ => Err(IrError::shape_detail(
                ARG_KIND,
                format!("argument {index} is not an integer"),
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
    /// # Errors
    /// [`IrError::Shape`] on a metadata operand, which is an argument LLVM
    /// accepts at a call and which no signature can declare a parameter for.
    /// Nothing in the language lowers to one; the refusal is here so that
    /// staying true is not a thing to remember.
    pub fn param_types(&self) -> IrResult<Vec<BasicMetadataTypeEnum<'ctx>>> {
        self.values.iter().map(param_type_of).collect()
    }

    /// The signature of a callee taking these arguments and answering `ret`.
    ///
    /// # Errors
    /// As [`Self::param_types`].
    pub fn fn_type(&self, ret: BasicTypeEnum<'ctx>) -> IrResult<FunctionType<'ctx>> {
        Ok(ret.fn_type(&self.param_types()?, false))
    }

    /// The signature of a callee taking these arguments and answering nothing.
    ///
    /// # Errors
    /// As [`Self::param_types`].
    pub fn fn_type_void(&self, ctx: &'ctx Context) -> IrResult<FunctionType<'ctx>> {
        Ok(ctx.void_type().fn_type(&self.param_types()?, false))
    }

    /// The signature of an uncatalogued runtime symbol taking these arguments —
    /// see [`ShapedReturn`].
    ///
    /// # Errors
    /// As [`Self::param_types`].
    pub fn shaped_fn_type(
        &self,
        ctx: &'ctx Context,
        ret: ShapedReturn,
    ) -> IrResult<FunctionType<'ctx>> {
        Ok(shaped_fn_type(ctx, &self.param_types()?, ret))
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
    /// As [`Self::param_types`].
    pub fn mismatch_against(&self, callee: FunctionValue<'ctx>) -> IrResult<Option<ArgMismatch>> {
        let declared = callee.get_type().get_param_types();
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
    pub fn push(&mut self, ty: impl Into<BasicMetadataTypeEnum<'ctx>>) {
        self.types.push(ty.into());
    }

    /// Append one parameter type, fluently.
    #[must_use]
    pub fn and(mut self, ty: impl Into<BasicMetadataTypeEnum<'ctx>>) -> Self {
        self.push(ty);
        self
    }

    /// Insert `ty` at the front — a receiver prepended to a method's
    /// parameters, or an environment pointer to a closure's.
    pub fn push_front(&mut self, ty: impl Into<BasicMetadataTypeEnum<'ctx>>) {
        self.types.insert(0, ty.into());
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
    #[must_use]
    pub fn fn_type(&self, ret: BasicTypeEnum<'ctx>) -> FunctionType<'ctx> {
        ret.fn_type(&self.types, false)
    }

    /// The signature answering nothing.
    #[must_use]
    pub fn fn_type_void(&self, ctx: &'ctx Context) -> FunctionType<'ctx> {
        ctx.void_type().fn_type(&self.types, false)
    }
}

/// How a call's arguments fail to fit the callee, when they do.
///
/// Data, not a message: which argument and what the two sides say is the
/// kernel's to find, and the sentence a user reads is the back end's to write
/// (CONV-008). The types are rendered as LLVM spells them — `i64`, `ptr` — so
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
///
/// inkwell's `Display` wraps the printed type in quotes; a diagnostic that
/// carried them would read `takes "i64"`, which is a quoted string where the
/// reader expects the token they will see in the module.
fn llvm_spelling(ty: &BasicMetadataTypeEnum<'_>) -> String {
    ty.to_string().trim_matches('"').to_string()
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
