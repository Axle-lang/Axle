use crate::codegen::Codegen;
use crate::error::{internal_err, llvm_err, CodegenError};
use crate::emit::error_messages;
use crate::emit::labels;
use axle_ast::expression::{BinaryOp, UnaryOp};
use axle_ast::{AxleType, Expression};
use inkwell::values::BasicValueEnum;

/// `true` when `op` is `+` and at least one operand is a String —
/// the concat overload.
fn is_string_concat(op: &BinaryOp, left: &AxleType, right: &AxleType) -> bool {
    matches!(op, BinaryOp::Add)
        && (matches!(left, AxleType::String) || matches!(right, AxleType::String))
}

/// Result type of a binary arithmetic / comparison / logical operator.
///
/// Comparisons (`<`, `<=`, `>`, `>=`, `==`, `!=`) and logical (`&&`,
/// `||`) yield a boolean. Arithmetic, bitwise and range operators all
/// preserve the left operand's type — sema is responsible for
/// rejecting mismatched combinations.
fn arithmetic_result_type(op: &BinaryOp, left_type: AxleType) -> AxleType {
    match op {
        BinaryOp::Less
        | BinaryOp::LessEq
        | BinaryOp::Greater
        | BinaryOp::GreaterEq
        | BinaryOp::Eq
        | BinaryOp::NotEq
        | BinaryOp::And
        | BinaryOp::Or => AxleType::Boolean,

        BinaryOp::Add
        | BinaryOp::Sub
        | BinaryOp::Mul
        | BinaryOp::Div
        | BinaryOp::Mod
        | BinaryOp::BitAnd
        | BinaryOp::BitOr
        | BinaryOp::BitXor
        | BinaryOp::ShiftLeft
        | BinaryOp::ShiftRight
        | BinaryOp::Range
        | BinaryOp::RangeInclusive => left_type,
    }
}

/// Binary operators: dispatches to integer or float handlers based on result type
impl<'ctx> Codegen<'ctx> {
    pub fn codegen_binary_op(
        &mut self,
        left: &Expression,
        op: &BinaryOp,
        right: &Expression,
        expr: &Expression,
    ) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        let left_type = self.get_expr_type(left)?;
        let right_type = self.get_expr_type(right)?;

        if is_string_concat(op, &left_type, &right_type) {
            return self.codegen_add_as_string_concat(left, right);
        }

        let lhs = self.codegen_expression(left)?;
        let rhs = self.codegen_expression(right)?;
        let result_type = arithmetic_result_type(op, left_type);
        self.dispatch_binary_op_by_type(lhs, op, rhs, &result_type, expr.span)
    }

    /// `+` with at least one String operand: stringify both sides and
    /// route to the runtime concat path. Mirrors the sema rule in
    /// `pass2_resolution::expr_string_concat`.
    fn codegen_add_as_string_concat(
        &mut self,
        left: &Expression,
        right: &Expression,
    ) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        let lhs_str = self.codegen_expr_to_string(left)?;
        let rhs_str = self.codegen_expr_to_string(right)?;
        self.codegen_string_concat(&lhs_str, &rhs_str)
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

    /// Helper: Emit a binary integer operation, handling the common map/map_err pattern.
    fn emit_int_binop<F>(&self, f: F, error_msg: &str) -> Result<BasicValueEnum<'ctx>, CodegenError>
    where
        F: FnOnce(
            &inkwell::builder::Builder<'ctx>,
        )
            -> Result<inkwell::values::IntValue<'ctx>, inkwell::builder::BuilderError>,
    {
        f(&self.builder)
            .map(|v| v.into())
            .map_err(|_| llvm_err(error_msg))
    }

    /// Helper: Emit any operation returning a BasicValue, handling the common map/map_err pattern.
    /// Used for float arithmetic, float comparisons, and other similar patterns.
    fn emit_float_op<F, V>(
        &self,
        f: F,
        error_msg: &str,
    ) -> Result<BasicValueEnum<'ctx>, CodegenError>
    where
        F: FnOnce(
            &inkwell::builder::Builder<'ctx>,
        ) -> Result<V, inkwell::builder::BuilderError>,
        V: Into<BasicValueEnum<'ctx>>,
    {
        f(&self.builder)
            .map(|v| v.into())
            .map_err(|_| llvm_err(error_msg))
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
            BinaryOp::Add => self.emit_int_binop(
                |b| b.build_int_add(l, r, labels::ADD),
                error_messages::ERR_INT_ADD,
            ),
            BinaryOp::Sub => self.emit_int_binop(
                |b| b.build_int_sub(l, r, labels::SUB),
                error_messages::ERR_INT_SUB,
            ),
            BinaryOp::Mul => self.emit_int_binop(
                |b| b.build_int_mul(l, r, labels::MUL),
                error_messages::ERR_INT_MUL,
            ),
            BinaryOp::Div => self.emit_int_binop(
                |b| b.build_int_signed_div(l, r, labels::DIV),
                error_messages::ERR_INT_DIV,
            ),
            BinaryOp::Mod => self.emit_int_binop(
                |b| b.build_int_signed_rem(l, r, labels::MOD_),
                error_messages::ERR_INT_MOD,
            ),
            // Comparison
            BinaryOp::Eq => self.emit_int_binop(
                |b| b.build_int_compare(inkwell::IntPredicate::EQ, l, r, labels::EQ),
                error_messages::ERR_INT_CMP,
            ),
            BinaryOp::NotEq => self.emit_int_binop(
                |b| b.build_int_compare(inkwell::IntPredicate::NE, l, r, labels::NE),
                error_messages::ERR_INT_CMP,
            ),
            BinaryOp::Less => self.emit_int_binop(
                |b| b.build_int_compare(inkwell::IntPredicate::SLT, l, r, labels::LT),
                error_messages::ERR_INT_CMP,
            ),
            BinaryOp::LessEq => self.emit_int_binop(
                |b| b.build_int_compare(inkwell::IntPredicate::SLE, l, r, labels::LE),
                error_messages::ERR_INT_CMP,
            ),
            BinaryOp::Greater => self.emit_int_binop(
                |b| b.build_int_compare(inkwell::IntPredicate::SGT, l, r, labels::GT),
                error_messages::ERR_INT_CMP,
            ),
            BinaryOp::GreaterEq => self.emit_int_binop(
                |b| b.build_int_compare(inkwell::IntPredicate::SGE, l, r, labels::GE),
                error_messages::ERR_INT_CMP,
            ),
            // Logical: && and || on ints (treat as bitwise AND/OR)
            BinaryOp::And => self.emit_int_binop(
                |b| b.build_and(l, r, labels::AND),
                error_messages::ERR_INT_AND,
            ),
            BinaryOp::Or => {
                self.emit_int_binop(|b| b.build_or(l, r, labels::OR), error_messages::ERR_INT_OR)
            }
            // Bitwise
            BinaryOp::BitAnd => self.emit_int_binop(
                |b| b.build_and(l, r, labels::BITAND),
                error_messages::ERR_INT_AND,
            ),
            BinaryOp::BitOr => self.emit_int_binop(
                |b| b.build_or(l, r, labels::BITOR),
                error_messages::ERR_INT_OR,
            ),
            BinaryOp::BitXor => self.emit_int_binop(
                |b| b.build_xor(l, r, labels::BITXOR),
                error_messages::ERR_INT_XOR,
            ),
            // Shifts
            BinaryOp::ShiftLeft => self.emit_int_binop(
                |b| b.build_left_shift(l, r, labels::SHL),
                error_messages::ERR_INT_SHL,
            ),
            BinaryOp::ShiftRight => self.emit_int_binop(
                |b| b.build_right_shift(l, r, true, labels::SHR),
                error_messages::ERR_INT_SHR,
            ),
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
            BinaryOp::Add => self.emit_float_op(
                |b| b.build_float_add(l, r, labels::FADD),
                error_messages::ERR_FLOAT_ADD,
            ),
            BinaryOp::Sub => self.emit_float_op(
                |b| b.build_float_sub(l, r, labels::FSUB),
                error_messages::ERR_FLOAT_SUB,
            ),
            BinaryOp::Mul => self.emit_float_op(
                |b| b.build_float_mul(l, r, labels::FMUL),
                error_messages::ERR_FLOAT_MUL,
            ),
            BinaryOp::Div => self.emit_float_op(
                |b| b.build_float_div(l, r, labels::FDIV),
                error_messages::ERR_FLOAT_DIV,
            ),
            BinaryOp::Mod => self.emit_float_op(
                |b| b.build_float_rem(l, r, labels::FREM),
                error_messages::ERR_FLOAT_MOD,
            ),
            // Comparison
            BinaryOp::Eq => self.emit_float_op(
                |b| b.build_float_compare(inkwell::FloatPredicate::OEQ, l, r, labels::FEQ),
                error_messages::ERR_FLOAT_CMP,
            ),
            BinaryOp::NotEq => self.emit_float_op(
                |b| b.build_float_compare(inkwell::FloatPredicate::ONE, l, r, labels::FNE),
                error_messages::ERR_FLOAT_CMP,
            ),
            BinaryOp::Less => self.emit_float_op(
                |b| b.build_float_compare(inkwell::FloatPredicate::OLT, l, r, labels::FLT),
                error_messages::ERR_FLOAT_CMP,
            ),
            BinaryOp::LessEq => self.emit_float_op(
                |b| b.build_float_compare(inkwell::FloatPredicate::OLE, l, r, labels::FLE),
                error_messages::ERR_FLOAT_CMP,
            ),
            BinaryOp::Greater => self.emit_float_op(
                |b| b.build_float_compare(inkwell::FloatPredicate::OGT, l, r, labels::FGT),
                error_messages::ERR_FLOAT_CMP,
            ),
            BinaryOp::GreaterEq => self.emit_float_op(
                |b| b.build_float_compare(inkwell::FloatPredicate::OGE, l, r, labels::FGE),
                error_messages::ERR_FLOAT_CMP,
            ),
            // Not applicable to floats
            BinaryOp::And | BinaryOp::Or => {
                Err(internal_err(error_messages::ERR_LOGICAL_OPS_ON_FLOATS))
            }
            BinaryOp::BitAnd | BinaryOp::BitOr | BinaryOp::BitXor => Err(internal_err(
                error_messages::ERR_BITWISE_NOT_APPLICABLE_TO_FLOATS,
            )),
            BinaryOp::ShiftLeft | BinaryOp::ShiftRight => Err(internal_err(
                error_messages::ERR_SHIFT_NOT_APPLICABLE_TO_FLOATS,
            )),
            BinaryOp::Range | BinaryOp::RangeInclusive => {
                // Range on floats - convert to i64 first, then create range
                let start_i64 = self
                    .builder
                    .build_float_to_signed_int(
                        l,
                        self.context.i64_type(),
                        labels::FLOAT_TO_I64_START,
                    )
                    .map_err(|_| llvm_err("Failed to convert float range start to i64"))?;
                let end_i64 = self
                    .builder
                    .build_float_to_signed_int(r, self.context.i64_type(), labels::FLOAT_TO_I64_END)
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

        // Allocate the range struct — entry-block helper avoids stack
        // growth when a range literal appears inside a loop body.
        let alloca =
            self.create_entry_block_alloca_llvm(range_type.into(), labels::RANGE_ALLOCA)?;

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
                        .map_err(|_| llvm_err(error_messages::ERR_INT_NEG))
                } else if self.type_mapper.is_float_type(&result_type) {
                    let float_val = val.into_float_value();
                    self.builder
                        .build_float_neg(float_val, labels::FNEG)
                        .map(|v| v.into())
                        .map_err(|_| llvm_err(error_messages::ERR_FLOAT_NEG))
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
                    .map_err(|_| llvm_err(error_messages::ERR_LOGICAL_NOT))
            }
            UnaryOp::BitNot => {
                let int_val = val.into_int_value();
                self.builder
                    .build_not(int_val, labels::BITNOT)
                    .map(|v| v.into())
                    .map_err(|_| llvm_err(error_messages::ERR_BITWISE_NOT))
            }
        }
    }
}
