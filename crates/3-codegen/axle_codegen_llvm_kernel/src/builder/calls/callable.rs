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
//! companion [`crate::builder::types::fat_ptr`] assembles and splits the two-pointer
//! aggregate itself; this module is about the *signature* that aggregate's
//! code half carries, and about calling either shape.

use crate::builder::{
    CallArgs, CallSite, FnBuilder, FnParams, FnRepr, IrResult, Pointer, Repr, Types,
};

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

/// A function value an indirect call goes through: its code pointer, and the
/// environment it carries when it is fat.
///
/// The shape and the pointers are one fact — a fat value *has* an environment.
/// Split into a shape beside an optional environment, `Fat` with nothing to
/// append is a call one operand short of its signature, and no type names it.
/// Here the `Fat` variant carries its environment, so that call is unspellable
/// and [`shape`](Self::shape) answers for the signature from the same variant.
#[derive(Debug, Clone, Copy)]
pub enum Callee<'ctx> {
    /// A bare code address. Called with exactly the declared parameters.
    Thin(Pointer<'ctx>),
    /// A `{ code, env }` pair, code first. The code pointer takes the
    /// environment as its trailing parameter.
    Fat {
        /// The code half.
        code: Pointer<'ctx>,
        /// The environment half.
        env: Pointer<'ctx>,
    },
}

impl<'ctx> Callee<'ctx> {
    /// The shape this value carries, read off the variant so a call and the
    /// signature derived from it cannot disagree about the environment.
    #[must_use]
    pub fn shape(self) -> CallShape {
        match self {
            Self::Thin(_) => CallShape::Thin,
            Self::Fat { .. } => CallShape::Fat,
        }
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
    types: Types<'ctx>,
    ret: Option<Repr<'ctx>>,
    params: &FnParams<'ctx>,
    shape: CallShape,
) -> FnRepr<'ctx> {
    let mut all = params.clone();
    if !shape.is_thin() {
        all.push(types.pointer());
    }
    match ret {
        None => all.fn_type_void(types),
        Some(t) => all.fn_type(t),
    }
}

impl<'ctx, 'a> FnBuilder<'ctx, 'a> {
    /// Call through a function value.
    ///
    /// The callee carries its own shape: [`Callee::Thin`] *is* the code
    /// pointer, [`Callee::Fat`] the pair whose environment is appended. A fat
    /// call cannot be built without that environment, which keeps the operand
    /// count in step with the `fn_ty` the caller derived from
    /// [`Callee::shape`].
    pub fn call_through(
        &self,
        fn_ty: FnRepr<'ctx>,
        callee: Callee<'ctx>,
        args: &CallArgs<'ctx>,
        name: &str,
    ) -> IrResult<CallSite<'ctx>> {
        let mut all = args.clone();
        let code = match callee {
            Callee::Thin(code) => code,
            Callee::Fat { code, env } => {
                all.push(env);
                code
            }
        };
        self.call_indirect(fn_ty, code, &all, name)
    }
}

#[cfg(test)]
mod tests {
    use axle_common::IntBits;

    use super::*;
    use crate::ir::Context;

    #[test]
    fn test_code_fn_type_thin_takes_exactly_the_declared_parameters() {
        let ctx = Context::new();
        let i32t = ctx.types().int(IntBits::B32);
        let ty = code_fn_type(
            ctx.types(),
            Some(i32t.into()),
            &FnParams::new().and(i32t).and(i32t),
            CallShape::Thin,
        );
        assert_eq!(ty.param_count(), 2);
    }

    /// The pair is the point: the same declared parameters, one shape
    /// longer. A test on the fat form alone would pass over a build that
    /// had stopped appending the env at all.
    #[test]
    fn test_code_fn_type_fat_appends_the_environment_last() {
        let ctx = Context::new();
        let i32t = ctx.types().int(IntBits::B32);
        let ty = code_fn_type(
            ctx.types(),
            Some(i32t.into()),
            &FnParams::new().and(i32t).and(i32t),
            CallShape::Fat,
        );
        assert_eq!(ty.param_count(), 3);
        let params = ty.params();
        assert!(
            params[2].as_pointer().is_some(),
            "the trailing parameter is the environment pointer"
        );
        assert!(
            params[0].as_int().is_some() && params[1].as_int().is_some(),
            "and the declared parameters keep slots 0..n"
        );
    }

    #[test]
    fn test_code_fn_type_void_return_is_a_void_function() {
        let ctx = Context::new();
        let ty = code_fn_type(ctx.types(), None, &FnParams::new(), CallShape::Thin);
        assert_eq!(ty.returns(), None);
        assert_eq!(ty.param_count(), 0);
    }

    #[test]
    fn test_shape_is_thin_answers_for_both() {
        assert!(CallShape::Thin.is_thin());
        assert!(!CallShape::Fat.is_thin());
    }

    /// The shape is the variant, not a second field beside it: a `Fat` value
    /// always has its environment, so the signature derived from `shape()`
    /// and the operands `call_through` appends cannot come out of step.
    #[test]
    fn test_callee_shape_follows_the_variant() {
        let ctx = Context::new();
        let p = ctx.types().pointer().const_null();
        let fat = Callee::Fat { code: p, env: p };

        assert!(Callee::Thin(p).shape().is_thin());
        assert!(!fat.shape().is_thin());
    }
}
