//! Callable shapes — the two representations a function *value* can have,
//! and the one place that knows the difference.
//!
//! A back-end that supports closures has to carry a captured environment
//! alongside the code, and the usual answer is a fat `{ ptr code, ptr env }`
//! whose code pointer takes the environment as a trailing parameter. That
//! lets one indirect-call site invoke a capturing lambda and a bare function
//! through a single shape. It is also, exactly, what a foreign ABI cannot
//! accept: a C caller passes the parameters that were declared and no
//! environment, and it stores one word, not two.
//!
//! So there are two shapes, not one convention over one representation, and
//! this module owns both — the signature a code pointer of each shape has,
//! and the call each is invoked through. Which shape a given value has is the
//! caller's fact; the kernel only builds what it is told.
//!
//! Pure inkwell mechanism — references no Axle domain type (R-09). The
//! companion [`super::fat_ptr`] assembles and splits the two-pointer
//! aggregate itself; this module is about the *signature* that aggregate's
//! code half carries, and about calling either shape.

use inkwell::context::Context;
use inkwell::types::{BasicMetadataTypeEnum, BasicType, BasicTypeEnum, FunctionType};
use inkwell::values::{BasicMetadataValueEnum, CallSiteValue, PointerValue};
use inkwell::AddressSpace;

use super::{FnBuilder, IrResult};

/// How a function value carries — and therefore how it is called.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CallShape {
    /// One machine word holding the function's own address. Called with
    /// exactly the declared parameters. What a foreign ABI accepts, and
    /// the only shape something outside the module can produce or consume.
    Thin,
    /// A `{ ptr code, ptr env }` pair whose code pointer takes the
    /// environment as a **trailing** parameter. The env sits last
    /// precisely so the declared parameters keep their natural slots
    /// `0..n` — every param-position attribute then needs no offset, and
    /// a body compiled for this shape can ignore the extra argument when
    /// there is nothing to capture.
    Fat,
}

impl CallShape {
    /// `true` when a value of this shape is a bare code address. Asked in
    /// one place so the two representations are never told apart by a
    /// condition spelled out at a use site.
    pub fn is_thin(self) -> bool {
        matches!(self, Self::Thin)
    }
}

/// The LLVM signature a code pointer of `shape` carries.
///
/// `ret` is `None` for a function returning nothing. `params` are the
/// declared parameters, in source order, and are **not** modified: the
/// environment, when the shape has one, is appended after them.
///
/// The single builder of the fat convention. A second site appending the
/// env itself would be a second definition of where it sits, and the two
/// would agree until one of them was edited.
pub fn code_fn_type<'ctx>(
    ctx: &'ctx Context,
    ret: Option<BasicTypeEnum<'ctx>>,
    params: &[BasicMetadataTypeEnum<'ctx>],
    shape: CallShape,
) -> FunctionType<'ctx> {
    let mut all: Vec<BasicMetadataTypeEnum<'ctx>> = params.to_vec();
    if !shape.is_thin() {
        all.push(
            ctx.ptr_type(AddressSpace::default())
                .as_basic_type_enum()
                .into(),
        );
    }
    match ret {
        None => ctx.void_type().fn_type(&all, false),
        Some(t) => t.fn_type(&all, false),
    }
}

impl<'ctx, 'a> FnBuilder<'ctx, 'a> {
    /// Call through a function value of `shape`.
    ///
    /// `callee` is the code pointer: for [`CallShape::Thin`] the value
    /// itself, for [`CallShape::Fat`] the `code` half the caller has
    /// already split out. `env` is appended for the fat shape and ignored
    /// for the thin one — passing one for a thin call would put an
    /// argument on the stack that the callee never reads, which is the
    /// mismatch this signature makes unwritable.
    ///
    /// # Errors
    /// Propagates an inkwell [`super::IrError`] from the underlying
    /// indirect call.
    pub fn call_through(
        &self,
        fn_ty: FunctionType<'ctx>,
        callee: PointerValue<'ctx>,
        args: &[BasicMetadataValueEnum<'ctx>],
        env: Option<PointerValue<'ctx>>,
        shape: CallShape,
        name: &str,
    ) -> IrResult<CallSiteValue<'ctx>> {
        let mut all: Vec<BasicMetadataValueEnum<'ctx>> = args.to_vec();
        if !shape.is_thin() {
            if let Some(e) = env {
                all.push(e.into());
            }
        }
        self.call_indirect(fn_ty, callee, &all, name)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use inkwell::context::Context;

    #[test]
    fn test_code_fn_type_thin_takes_exactly_the_declared_parameters() {
        let ctx = Context::create();
        let i32t = ctx.i32_type();
        let ty = code_fn_type(
            &ctx,
            Some(i32t.as_basic_type_enum()),
            &[i32t.into(), i32t.into()],
            CallShape::Thin,
        );
        assert_eq!(ty.count_param_types(), 2);
    }

    /// The pair is the point: the same declared parameters, one shape
    /// longer. A test on the fat form alone would pass over a build that
    /// had stopped appending the env at all.
    #[test]
    fn test_code_fn_type_fat_appends_the_environment_last() {
        let ctx = Context::create();
        let i32t = ctx.i32_type();
        let ty = code_fn_type(
            &ctx,
            Some(i32t.as_basic_type_enum()),
            &[i32t.into(), i32t.into()],
            CallShape::Fat,
        );
        assert_eq!(ty.count_param_types(), 3);
        let params = ty.get_param_types();
        assert!(
            params[2].is_pointer_type(),
            "the trailing parameter is the environment pointer"
        );
        assert!(
            params[0].is_int_type() && params[1].is_int_type(),
            "and the declared parameters keep slots 0..n"
        );
    }

    #[test]
    fn test_code_fn_type_void_return_is_a_void_function() {
        let ctx = Context::create();
        let ty = code_fn_type(&ctx, None, &[], CallShape::Thin);
        assert_eq!(ty.get_return_type(), None);
        assert_eq!(ty.count_param_types(), 0);
    }

    #[test]
    fn test_shape_is_thin_answers_for_both() {
        assert!(CallShape::Thin.is_thin());
        assert!(!CallShape::Fat.is_thin());
    }
}
