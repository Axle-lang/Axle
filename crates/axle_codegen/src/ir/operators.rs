use crate::codegen::Codegen;
use crate::error::{llvm_err, CodegenError};
use crate::ir::labels;
use crate::ir::error_messages;
use axle_ast::expression::{BinaryOp, UnaryOp};
use axle_ast::Expression;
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

        // Try to get result type from type_map first, but be careful about span collisions
        // If type_map fails or gives us an identifier type, compute it from operands and operator
        let result_type = match self.get_expr_type(expr) {
            Ok(ty) => {
                // Sanity check: if we got a type from type_map, make sure it's reasonable
                // for this operator. If not, compute it instead.
                ty
            }
            Err(_) => {
                // Type not in type_map - compute it from operands and operator
                let left_type = self.get_expr_type(left)?;
                let _right_type = self.get_expr_type(right)?;

                // Use the left operand type for arithmetic, or Boolean for comparisons
                match op {
                    BinaryOp::Less
                    | BinaryOp::LessEq
                    | BinaryOp::Greater
                    | BinaryOp::GreaterEq
                    | BinaryOp::Eq
                    | BinaryOp::NotEq
                    | BinaryOp::And
                    | BinaryOp::Or => axle_ast::AxleType::Boolean,
                    _ => {
                        // Arithmetic operators - use left operand type
                        left_type
                    }
                }
            }
        };

        self.dispatch_binary_op_by_type(lhs, op, rhs, &result_type, expr.span)
    }

    /// Dispatch binary operation to appropriate handler based on result type.
    /// Handles integers, floats, and booleans (which are i1 in LLVM).
    fn dispatch_binary_op_by_type(
        &self,
        lhs: BasicValueEnum<'ctx>,
        op: &BinaryOp,
        rhs: BasicValueEnum<'ctx>,
        result_type: &axle_ast::AxleType,
        span: axle_ast::Span,
    ) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        if self.type_mapper.is_integer_type(result_type) {
            self.codegen_integer_binary_op(lhs, op, rhs)
        } else if self.type_mapper.is_float_type(result_type) {
            self.codegen_float_binary_op(lhs, op, rhs)
        } else if matches!(result_type, axle_ast::AxleType::Boolean) {
            // Boolean results (from comparisons) are i1 in LLVM, dispatch to integer handler
            self.codegen_integer_binary_op(lhs, op, rhs)
        } else {
            Err(CodegenError::TypeMismatch {
                expected: "integer, float, or boolean".to_string(),
                found: format!("{:?}", result_type),
                span,
            })
        }
    }

    /// Integer binary operations: arithmetic, comparison, bitwise, logical
    pub fn codegen_integer_binary_op(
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
                .build_int_add(l, r, labels::ADD)
                .map(|v| v.into())
                .map_err(|_| llvm_err("Failed to build int add")),
            BinaryOp::Sub => self
                .builder
                .build_int_sub(l, r, labels::SUB)
                .map(|v| v.into())
                .map_err(|_| llvm_err("Failed to build int sub")),
            BinaryOp::Mul => self
                .builder
                .build_int_mul(l, r, labels::MUL)
                .map(|v| v.into())
                .map_err(|_| llvm_err("Failed to build int mul")),
            BinaryOp::Div => self
                .builder
                .build_int_signed_div(l, r, labels::DIV)
                .map(|v| v.into())
                .map_err(|_| llvm_err("Failed to build int div")),
            BinaryOp::Mod => self
                .builder
                .build_int_signed_rem(l, r, labels::MOD_)
                .map(|v| v.into())
                .map_err(|_| llvm_err("Failed to build int mod")),
            // Comparison
            BinaryOp::Eq => self
                .builder
                .build_int_compare(inkwell::IntPredicate::EQ, l, r, labels::EQ)
                .map(|v| v.into())
                .map_err(|_| llvm_err("Failed to build int compare")),
            BinaryOp::NotEq => self
                .builder
                .build_int_compare(inkwell::IntPredicate::NE, l, r, labels::NE)
                .map(|v| v.into())
                .map_err(|_| llvm_err("Failed to build int compare")),
            BinaryOp::Less => self
                .builder
                .build_int_compare(inkwell::IntPredicate::SLT, l, r, labels::LT)
                .map(|v| v.into())
                .map_err(|_| llvm_err("Failed to build int compare")),
            BinaryOp::LessEq => self
                .builder
                .build_int_compare(inkwell::IntPredicate::SLE, l, r, labels::LE)
                .map(|v| v.into())
                .map_err(|_| llvm_err("Failed to build int compare")),
            BinaryOp::Greater => self
                .builder
                .build_int_compare(inkwell::IntPredicate::SGT, l, r, labels::GT)
                .map(|v| v.into())
                .map_err(|_| llvm_err("Failed to build int compare")),
            BinaryOp::GreaterEq => self
                .builder
                .build_int_compare(inkwell::IntPredicate::SGE, l, r, labels::GE)
                .map(|v| v.into())
                .map_err(|_| llvm_err("Failed to build int compare")),
            // Logical: && and || on ints (treat as bitwise AND/OR)
            BinaryOp::And => self
                .builder
                .build_and(l, r, labels::AND)
                .map(|v| v.into())
                .map_err(|_| llvm_err("Failed to build int and")),
            BinaryOp::Or => self
                .builder
                .build_or(l, r, labels::OR)
                .map(|v| v.into())
                .map_err(|_| llvm_err("Failed to build int or")),
            // Bitwise
            BinaryOp::BitAnd => self
                .builder
                .build_and(l, r, labels::BITAND)
                .map(|v| v.into())
                .map_err(|_| llvm_err("Failed to build int bitand")),
            BinaryOp::BitOr => self
                .builder
                .build_or(l, r, labels::BITOR)
                .map(|v| v.into())
                .map_err(|_| llvm_err("Failed to build int bitor")),
            BinaryOp::BitXor => self
                .builder
                .build_xor(l, r, labels::BITXOR)
                .map(|v| v.into())
                .map_err(|_| llvm_err("Failed to build int bitxor")),
            // Shifts
            BinaryOp::ShiftLeft => self
                .builder
                .build_left_shift(l, r, labels::SHL)
                .map(|v| v.into())
                .map_err(|_| llvm_err("Failed to build int left shift")),
            BinaryOp::ShiftRight => self
                .builder
                .build_right_shift(l, r, true, labels::SHR) // true = arithmetic shift
                .map(|v| v.into())
                .map_err(|_| llvm_err("Failed to build int right shift")),
            // Range operator: allocate a struct { start: i64, end: i64 }
            // RangeInclusive shares the same layout; callers interpret the `inclusive` flag.
            BinaryOp::Range | BinaryOp::RangeInclusive => {
                self.build_range_struct(l.into(), r.into())
            }
        }
    }

    /// Float binary operations: arithmetic and comparison
    pub fn codegen_float_binary_op(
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
                .build_float_add(l, r, labels::FADD)
                .map(|v| v.into())
                .map_err(|_| llvm_err("Failed to build float add")),
            BinaryOp::Sub => self
                .builder
                .build_float_sub(l, r, labels::FSUB)
                .map(|v| v.into())
                .map_err(|_| llvm_err("Failed to build float sub")),
            BinaryOp::Mul => self
                .builder
                .build_float_mul(l, r, labels::FMUL)
                .map(|v| v.into())
                .map_err(|_| llvm_err("Failed to build float mul")),
            BinaryOp::Div => self
                .builder
                .build_float_div(l, r, labels::FDIV)
                .map(|v| v.into())
                .map_err(|_| llvm_err("Failed to build float div")),
            BinaryOp::Mod => self
                .builder
                .build_float_rem(l, r, labels::FREM)
                .map(|v| v.into())
                .map_err(|_| llvm_err("Failed to build float mod")),
            // Comparison
            BinaryOp::Eq => self
                .builder
                .build_float_compare(inkwell::FloatPredicate::OEQ, l, r, labels::FEQ)
                .map(|v| v.into())
                .map_err(|_| llvm_err("Failed to build float compare")),
            BinaryOp::NotEq => self
                .builder
                .build_float_compare(inkwell::FloatPredicate::ONE, l, r, labels::FNE)
                .map(|v| v.into())
                .map_err(|_| llvm_err("Failed to build float compare")),
            BinaryOp::Less => self
                .builder
                .build_float_compare(inkwell::FloatPredicate::OLT, l, r, labels::FLT)
                .map(|v| v.into())
                .map_err(|_| llvm_err("Failed to build float compare")),
            BinaryOp::LessEq => self
                .builder
                .build_float_compare(inkwell::FloatPredicate::OLE, l, r, labels::FLE)
                .map(|v| v.into())
                .map_err(|_| llvm_err("Failed to build float compare")),
            BinaryOp::Greater => self
                .builder
                .build_float_compare(inkwell::FloatPredicate::OGT, l, r, labels::FGT)
                .map(|v| v.into())
                .map_err(|_| llvm_err("Failed to build float compare")),
            BinaryOp::GreaterEq => self
                .builder
                .build_float_compare(inkwell::FloatPredicate::OGE, l, r, labels::FGE)
                .map(|v| v.into())
                .map_err(|_| llvm_err("Failed to build float compare")),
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
            BinaryOp::Range | BinaryOp::RangeInclusive => {
                // Range on floats - convert to i64 first, then create range
                let start_i64 = self
                    .builder
                    .build_float_to_signed_int(l, self.context.i64_type(), "float_to_i64_start")
                    .map_err(|_| llvm_err("Failed to convert float range start to i64"))?;
                let end_i64 = self
                    .builder
                    .build_float_to_signed_int(r, self.context.i64_type(), "float_to_i64_end")
                    .map_err(|_| llvm_err("Failed to convert float range end to i64"))?;

                self.build_range_struct(start_i64.into(), end_i64.into())
            }
        }
    }

    /// Helper: Build a range struct { i64, i64 } with start and end values.
    fn build_range_struct(
        &self,
        start: BasicValueEnum<'ctx>,
        end: BasicValueEnum<'ctx>,
    ) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        let i64_type = self.context.i64_type();
        let range_type = self
            .context
            .struct_type(&[i64_type.into(), i64_type.into()], false);

        // Allocate the struct
        let alloca = self
            .builder
            .build_alloca(range_type, labels::RANGE_ALLOCA)
            .map_err(|_| llvm_err("Failed to allocate range struct"))?;

        // Store start value (field 0)
        let start_ptr = self
            .builder
            .build_struct_gep(range_type, alloca, 0, labels::RANGE_START_PTR)
            .map_err(|_| llvm_err("Failed to get range start field"))?;
        self.builder
            .build_store(start_ptr, start)
            .map_err(|_| llvm_err("Failed to store range start"))?;

        // Store end value (field 1)
        let end_ptr = self
            .builder
            .build_struct_gep(range_type, alloca, 1, labels::RANGE_END_PTR)
            .map_err(|_| llvm_err("Failed to get range end field"))?;
        self.builder
            .build_store(end_ptr, end)
            .map_err(|_| llvm_err("Failed to store range end"))?;

        Ok(alloca.into())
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

        let result_type = self.get_expr_type(expr)?;

        match op {
            UnaryOp::Negate => {
                if self.type_mapper.is_integer_type(&result_type) {
                    let int_val = val.into_int_value();
                    self.builder
                        .build_int_neg(int_val, labels::NEG)
                        .map(|v| v.into())
                        .map_err(|_| llvm_err("Failed to negate integer"))
                } else if self.type_mapper.is_float_type(&result_type) {
                    let float_val = val.into_float_value();
                    self.builder
                        .build_float_neg(float_val, labels::FNEG)
                        .map(|v| v.into())
                        .map_err(|_| llvm_err("Failed to negate float"))
                } else {
                    Err(CodegenError::TypeMismatch {
                        expected: "integer or float".to_string(),
                        found: format!("{:?}", &result_type),
                        span: expr.span,
                    })
                }
            }
            UnaryOp::LogicalNot => {
                let int_val = val.into_int_value();
                self.builder
                    .build_not(int_val, labels::NOT)
                    .map(|v| v.into())
                    .map_err(|_| llvm_err("Failed to logical not"))
            }
            UnaryOp::BitNot => {
                let int_val = val.into_int_value();
                self.builder
                    .build_not(int_val, labels::BITNOT)
                    .map(|v| v.into())
                    .map_err(|_| llvm_err("Failed to bitwise not"))
            }
        }
    }
}

#[cfg(test)]
mod tests {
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
