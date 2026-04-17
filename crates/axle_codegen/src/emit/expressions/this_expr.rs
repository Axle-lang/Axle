//! `codegen_this` — load `self` in a method body.
use crate::codegen::Codegen;
use crate::error::{llvm_err, CodegenError};
use crate::emit::{error_messages, labels};
use inkwell::values::BasicValueEnum;
impl<'ctx> Codegen<'ctx> {
    pub fn codegen_this(&mut self) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        // Look up "self" in the current scope (first parameter of method)
        let ptr = self.scope
            .lookup(labels::SELF)
            .ok_or(CodegenError::Internal {
                message: error_messages::ERR_THIS_OUTSIDE_METHOD.to_string(),
            })?;
        // Load the actual *ClassName pointer from the alloca.
        // bind_parameters stores the class pointer INTO an alloca (alloca_self → *Counter).
        // We must load from it to get the usable *Counter pointer for struct GEP.
        let ptr_type = self.context.ptr_type(inkwell::AddressSpace::default());
        self.builder
            .build_load(ptr_type, ptr, labels::SELF)
            .map_err(|_| llvm_err(error_messages::ERR_FAILED_LOAD_THIS))
            .map(|v| v.into())
    }
}
