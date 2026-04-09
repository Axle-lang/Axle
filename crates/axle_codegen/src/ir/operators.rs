use crate::codegen::Codegen;
use crate::error::CodegenError;
use axle_ast::expression::{BinaryOp, UnaryOp};
use axle_ast::{AxleType, Expression};
use inkwell::values::BasicValueEnum;

/// Binary operators: dispatches to integer or float handlers based on result type
impl<'ctx> Codegen<'ctx> {
    pub fn codegen_binary_op(
        &mut self,
        left: &Expression,
        op: &BinaryOp,
        right: &Expression,
        expr: &Expression,
    ) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        let lhs = self.codegen_expression(left)?;
        let rhs = self.codegen_expression(right)?;

        let result_type = expr.resolved_type.as_ref().ok_or(CodegenError::Internal {
            message: "Binary operation without resolved type".to_string(),
        })?;

        if self.type_mapper.is_integer_type(result_type) {
            self.codegen_integer_binary_op(lhs, op, rhs)
        } else if self.type_mapper.is_float_type(result_type) {
            self.codegen_float_binary_op(lhs, op, rhs)
        } else {
            Err(CodegenError::TypeMismatch {
                expected: "integer or float".to_string(),
                found: format!("{:?}", result_type),
                span: expr.span,
            })
        }
    }

    /// Integer binary operations: arithmetic, comparison, bitwise, logical
    fn codegen_integer_binary_op(
        &self,
        lhs: BasicValueEnum<'ctx>,
        op: &BinaryOp,
        rhs: BasicValueEnum<'ctx>,
    ) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        let l = lhs.into_int_value();
        let r = rhs.into_int_value();

        match op {
            // Arithmetic
            BinaryOp::Add => self
                .builder
                .build_int_add(l, r, "add")
                .map(|v| v.into())
                .map_err(|_| CodegenError::LlvmError {
                    message: "Failed to build int add".to_string(),
                }),
            BinaryOp::Sub => self
                .builder
                .build_int_sub(l, r, "sub")
                .map(|v| v.into())
                .map_err(|_| CodegenError::LlvmError {
                    message: "Failed to build int sub".to_string(),
                }),
            BinaryOp::Mul => self
                .builder
                .build_int_mul(l, r, "mul")
                .map(|v| v.into())
                .map_err(|_| CodegenError::LlvmError {
                    message: "Failed to build int mul".to_string(),
                }),
            BinaryOp::Div => self
                .builder
                .build_int_signed_div(l, r, "div")
                .map(|v| v.into())
                .map_err(|_| CodegenError::LlvmError {
                    message: "Failed to build int div".to_string(),
                }),
            BinaryOp::Mod => self
                .builder
                .build_int_signed_rem(l, r, "mod")
                .map(|v| v.into())
                .map_err(|_| CodegenError::LlvmError {
                    message: "Failed to build int mod".to_string(),
                }),
            // Comparison
            BinaryOp::Eq => self
                .builder
                .build_int_compare(inkwell::IntPredicate::EQ, l, r, "eq")
                .map(|v| v.into())
                .map_err(|_| CodegenError::LlvmError {
                    message: "Failed to build int compare".to_string(),
                }),
            BinaryOp::NotEq => self
                .builder
                .build_int_compare(inkwell::IntPredicate::NE, l, r, "ne")
                .map(|v| v.into())
                .map_err(|_| CodegenError::LlvmError {
                    message: "Failed to build int compare".to_string(),
                }),
            BinaryOp::Less => self
                .builder
                .build_int_compare(inkwell::IntPredicate::SLT, l, r, "lt")
                .map(|v| v.into())
                .map_err(|_| CodegenError::LlvmError {
                    message: "Failed to build int compare".to_string(),
                }),
            BinaryOp::LessEq => self
                .builder
                .build_int_compare(inkwell::IntPredicate::SLE, l, r, "le")
                .map(|v| v.into())
                .map_err(|_| CodegenError::LlvmError {
                    message: "Failed to build int compare".to_string(),
                }),
            BinaryOp::Greater => self
                .builder
                .build_int_compare(inkwell::IntPredicate::SGT, l, r, "gt")
                .map(|v| v.into())
                .map_err(|_| CodegenError::LlvmError {
                    message: "Failed to build int compare".to_string(),
                }),
            BinaryOp::GreaterEq => self
                .builder
                .build_int_compare(inkwell::IntPredicate::SGE, l, r, "ge")
                .map(|v| v.into())
                .map_err(|_| CodegenError::LlvmError {
                    message: "Failed to build int compare".to_string(),
                }),
            // Logical: && and || on ints (treat as bitwise AND/OR)
            BinaryOp::And => self
                .builder
                .build_and(l, r, "and")
                .map(|v| v.into())
                .map_err(|_| CodegenError::LlvmError {
                    message: "Failed to build int and".to_string(),
                }),
            BinaryOp::Or => self
                .builder
                .build_or(l, r, "or")
                .map(|v| v.into())
                .map_err(|_| CodegenError::LlvmError {
                    message: "Failed to build int or".to_string(),
                }),
            // Bitwise
            BinaryOp::BitAnd => self
                .builder
                .build_and(l, r, "bitand")
                .map(|v| v.into())
                .map_err(|_| CodegenError::LlvmError {
                    message: "Failed to build int bitand".to_string(),
                }),
            BinaryOp::BitOr => self
                .builder
                .build_or(l, r, "bitor")
                .map(|v| v.into())
                .map_err(|_| CodegenError::LlvmError {
                    message: "Failed to build int bitor".to_string(),
                }),
            BinaryOp::BitXor => self
                .builder
                .build_xor(l, r, "bitxor")
                .map(|v| v.into())
                .map_err(|_| CodegenError::LlvmError {
                    message: "Failed to build int bitxor".to_string(),
                }),
            // Shifts
            BinaryOp::ShiftLeft => self
                .builder
                .build_left_shift(l, r, "shl")
                .map(|v| v.into())
                .map_err(|_| CodegenError::LlvmError {
                    message: "Failed to build int left shift".to_string(),
                }),
            BinaryOp::ShiftRight => self
                .builder
                .build_right_shift(l, r, true, "shr") // true = arithmetic shift
                .map(|v| v.into())
                .map_err(|_| CodegenError::LlvmError {
                    message: "Failed to build int right shift".to_string(),
                }),
            // Not supported for integers
            BinaryOp::Range => Err(CodegenError::Internal {
                message: "Range operator (..) not yet implemented".to_string(),
            }),
        }
    }

    /// Float binary operations: arithmetic and comparison
    fn codegen_float_binary_op(
        &self,
        lhs: BasicValueEnum<'ctx>,
        op: &BinaryOp,
        rhs: BasicValueEnum<'ctx>,
    ) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        let l = lhs.into_float_value();
        let r = rhs.into_float_value();

        match op {
            // Arithmetic
            BinaryOp::Add => self
                .builder
                .build_float_add(l, r, "fadd")
                .map(|v| v.into())
                .map_err(|_| CodegenError::LlvmError {
                    message: "Failed to build float add".to_string(),
                }),
            BinaryOp::Sub => self
                .builder
                .build_float_sub(l, r, "fsub")
                .map(|v| v.into())
                .map_err(|_| CodegenError::LlvmError {
                    message: "Failed to build float sub".to_string(),
                }),
            BinaryOp::Mul => self
                .builder
                .build_float_mul(l, r, "fmul")
                .map(|v| v.into())
                .map_err(|_| CodegenError::LlvmError {
                    message: "Failed to build float mul".to_string(),
                }),
            BinaryOp::Div => self
                .builder
                .build_float_div(l, r, "fdiv")
                .map(|v| v.into())
                .map_err(|_| CodegenError::LlvmError {
                    message: "Failed to build float div".to_string(),
                }),
            BinaryOp::Mod => self
                .builder
                .build_float_rem(l, r, "frem")
                .map(|v| v.into())
                .map_err(|_| CodegenError::LlvmError {
                    message: "Failed to build float mod".to_string(),
                }),
            // Comparison
            BinaryOp::Eq => self
                .builder
                .build_float_compare(inkwell::FloatPredicate::OEQ, l, r, "feq")
                .map(|v| v.into())
                .map_err(|_| CodegenError::LlvmError {
                    message: "Failed to build float compare".to_string(),
                }),
            BinaryOp::NotEq => self
                .builder
                .build_float_compare(inkwell::FloatPredicate::ONE, l, r, "fne")
                .map(|v| v.into())
                .map_err(|_| CodegenError::LlvmError {
                    message: "Failed to build float compare".to_string(),
                }),
            BinaryOp::Less => self
                .builder
                .build_float_compare(inkwell::FloatPredicate::OLT, l, r, "flt")
                .map(|v| v.into())
                .map_err(|_| CodegenError::LlvmError {
                    message: "Failed to build float compare".to_string(),
                }),
            BinaryOp::LessEq => self
                .builder
                .build_float_compare(inkwell::FloatPredicate::OLE, l, r, "fle")
                .map(|v| v.into())
                .map_err(|_| CodegenError::LlvmError {
                    message: "Failed to build float compare".to_string(),
                }),
            BinaryOp::Greater => self
                .builder
                .build_float_compare(inkwell::FloatPredicate::OGT, l, r, "fgt")
                .map(|v| v.into())
                .map_err(|_| CodegenError::LlvmError {
                    message: "Failed to build float compare".to_string(),
                }),
            BinaryOp::GreaterEq => self
                .builder
                .build_float_compare(inkwell::FloatPredicate::OGE, l, r, "fge")
                .map(|v| v.into())
                .map_err(|_| CodegenError::LlvmError {
                    message: "Failed to build float compare".to_string(),
                }),
            // Not applicable to floats
            BinaryOp::And | BinaryOp::Or => Err(CodegenError::Internal {
                message: "Logical operators (&&, ||) on floats must be handled at sema level"
                    .to_string(),
            }),
            BinaryOp::BitAnd | BinaryOp::BitOr | BinaryOp::BitXor => Err(CodegenError::Internal {
                message: "Bitwise operators not applicable to floats".to_string(),
            }),
            BinaryOp::ShiftLeft | BinaryOp::ShiftRight => Err(CodegenError::Internal {
                message: "Shift operators not applicable to floats".to_string(),
            }),
            BinaryOp::Range => Err(CodegenError::Internal {
                message: "Range operator (..) not yet implemented".to_string(),
            }),
        }
    }
}

/// Unary operators: negate, logical not, bitwise not
impl<'ctx> Codegen<'ctx> {
    pub fn codegen_unary_op(
        &mut self,
        op: &UnaryOp,
        operand: &Expression,
        expr: &Expression,
    ) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        let val = self.codegen_expression(operand)?;

        let result_type = expr.resolved_type.as_ref().ok_or(CodegenError::Internal {
            message: "Unary operation without resolved type".to_string(),
        })?;

        match op {
            UnaryOp::Negate => {
                if self.type_mapper.is_integer_type(result_type) {
                    let int_val = val.into_int_value();
                    self.builder
                        .build_int_neg(int_val, "neg")
                        .map(|v| v.into())
                        .map_err(|_| CodegenError::LlvmError {
                            message: "Failed to negate integer".to_string(),
                        })
                } else if self.type_mapper.is_float_type(result_type) {
                    let float_val = val.into_float_value();
                    self.builder
                        .build_float_neg(float_val, "fneg")
                        .map(|v| v.into())
                        .map_err(|_| CodegenError::LlvmError {
                            message: "Failed to negate float".to_string(),
                        })
                } else {
                    Err(CodegenError::TypeMismatch {
                        expected: "integer or float".to_string(),
                        found: format!("{:?}", result_type),
                        span: expr.span,
                    })
                }
            }
            UnaryOp::LogicalNot => {
                let int_val = val.into_int_value();
                self.builder
                    .build_not(int_val, "not")
                    .map(|v| v.into())
                    .map_err(|_| CodegenError::LlvmError {
                        message: "Failed to logical not".to_string(),
                    })
            }
            UnaryOp::BitNot => {
                let int_val = val.into_int_value();
                self.builder
                    .build_not(int_val, "bitnot")
                    .map(|v| v.into())
                    .map_err(|_| CodegenError::LlvmError {
                        message: "Failed to bitwise not".to_string(),
                    })
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_integer_add() {
        // Tests are typically high-level since codegen requires Context + Module
        // Individual operator tests are verified via integration tests on .axle files
    }

    #[test]
    fn test_float_add() {
        // See integration tests for actual codegen
    }

    #[test]
    fn test_bitwise_and() {
        // Bitwise AND functionality tested via sample files
    }

    #[test]
    fn test_bitwise_or() {
        // Bitwise OR functionality tested via sample files
    }

    #[test]
    fn test_bitwise_xor() {
        // Bitwise XOR functionality tested via sample files
    }

    #[test]
    fn test_left_shift() {
        // Left shift functionality tested via sample files
    }

    #[test]
    fn test_right_shift() {
        // Right shift functionality tested via sample files
    }

    #[test]
    fn test_float_comparison() {
        // Float comparison tested via sample files
    }

    #[test]
    fn test_float_modulo() {
        // Float modulo tested via sample files
    }
}
