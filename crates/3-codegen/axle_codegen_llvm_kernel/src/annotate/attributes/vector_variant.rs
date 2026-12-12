//! The vector routines a scalar call offers the loop vectoriser.
//!
//! LLVM widens a call inside a loop only when it knows a routine that takes
//! whole vectors: an intrinsic it can lower itself, or a function the call site
//! names. With neither, a widened call is undone at code generation into one
//! scalar call per lane. This door is the second case: it declares the routine
//! and names it on the call.
//!
//! Entry: a direct call whose callee takes and returns one floating-point
//! type. Exit: every named routine is declared in the module with that type
//! widened to the variant's lane count, and the call carries the list. A
//! refusal declares nothing and leaves the call as it was.

use inkwell::attributes::AttributeLoc;
use inkwell::types::{BasicMetadataTypeEnum, BasicTypeEnum, FloatType};
use inkwell::values::FunctionValue;

use super::labels::LL_VECTOR_VARIANT;
use crate::builder::sealed::Wraps;
use crate::builder::{CallSite, FnRepr, IrError, IrResult};
use crate::module::intrinsics::get_or_declare_fn;
use crate::module::ir_module::Module;

/// Fewest lanes a routine can stand for: one lane is the scalar call itself.
const MIN_LANES: u32 = 2;

/// One routine that computes `lanes` calls of a scalar function at once.
#[derive(Debug, Clone, Copy)]
pub struct VectorVariant<'a> {
    /// How many scalar calls one call of the routine replaces.
    pub lanes: u32,
    /// The routine's link symbol.
    pub routine: &'a str,
}

impl VectorVariant<'_> {
    /// The entry LLVM reads: the vector ABI's name for "`lanes` unmasked lanes,
    /// every parameter a vector" of `scalar`, bound to the routine.
    fn mapping(&self, scalar: &str, parameters: usize) -> String {
        format!(
            "_ZGV_LLVM_N{}{}_{}({})",
            self.lanes,
            "v".repeat(parameters),
            scalar,
            self.routine
        )
    }
}

/// Name `variants` on `site` as the vector forms of its callee, declaring each
/// in `module`.
///
/// # Errors
/// [`IrError::Shape`] when the call is indirect, when its callee is not a
/// function over one floating-point type, when a variant has fewer than two
/// lanes, or when a routine is already declared with another signature.
pub fn name_vector_variants<'ctx>(
    module: &Module<'ctx>,
    site: CallSite<'ctx>,
    variants: &[VectorVariant<'_>],
) -> IrResult<()> {
    let callee = site
        .llvm()
        .get_called_fn_value()
        .ok_or_else(|| IrError::shape(INDIRECT_CALL))?;
    let lane = uniform_float_lane(callee)?;
    let parameters = callee.count_params() as usize;
    if let Some(narrow) = variants.iter().find(|v| v.lanes < MIN_LANES) {
        return Err(IrError::shape_detail(TOO_FEW_LANES, narrow.routine));
    }
    // Every signature is checked before the first declaration, so a refusal
    // leaves the module without a half-declared set.
    let scalar = callee.get_name().to_string_lossy();
    let declared: Vec<(FnRepr<'ctx>, &VectorVariant<'_>)> = variants
        .iter()
        .map(|variant| {
            let vector = lane.vec_type(variant.lanes);
            let operands: Vec<BasicMetadataTypeEnum<'ctx>> = vec![vector.into(); parameters];
            (FnRepr::wrap(vector.fn_type(&operands, false)), variant)
        })
        .collect();
    for (ty, variant) in &declared {
        if let Some(existing) = module.function(variant.routine) {
            if existing.repr() != *ty {
                return Err(IrError::shape_detail(ROUTINE_DRIFT, variant.routine));
            }
        }
    }
    let mut mappings = Vec::with_capacity(declared.len());
    for (ty, variant) in declared {
        get_or_declare_fn(module, variant.routine, ty)?;
        mappings.push(variant.mapping(&scalar, parameters));
    }
    if mappings.is_empty() {
        return Ok(());
    }
    let attr = module
        .llvm()
        .get_context()
        .create_string_attribute(LL_VECTOR_VARIANT, &mappings.join(","));
    site.llvm().add_attribute(AttributeLoc::Function, attr);
    Ok(())
}

/// The one floating-point type `callee` takes and returns.
fn uniform_float_lane<'ctx>(callee: FunctionValue<'ctx>) -> IrResult<FloatType<'ctx>> {
    let ty = callee.get_type();
    let Some(BasicTypeEnum::FloatType(lane)) = ty.get_return_type() else {
        return Err(IrError::shape(NOT_A_FLOAT_ROUTINE));
    };
    let uniform = !ty.is_var_arg()
        && callee.count_params() > 0
        && ty
            .get_param_types()
            .into_iter()
            .all(|param| param == BasicMetadataTypeEnum::FloatType(lane));
    match uniform {
        true => Ok(lane),
        false => Err(IrError::shape(NOT_A_FLOAT_ROUTINE)),
    }
}

/// The call names no function, so there is no scalar name to map from.
const INDIRECT_CALL: &str = "name_vector_variants: the call is indirect";

/// The callee is not `T (T, …)` over one floating-point `T`.
const NOT_A_FLOAT_ROUTINE: &str =
    "name_vector_variants: the callee is not a function over one floating-point type";

/// A variant of one lane is the scalar call.
const TOO_FEW_LANES: &str = "name_vector_variants: a vector variant needs at least two lanes";

/// The routine is already declared, with a signature that is not the widened
/// callee's.
const ROUTINE_DRIFT: &str = "name_vector_variants: the routine is declared with another signature";
