//! Expression code generation.
//!
//! Converts typed AST expressions to LLVM IR values, including:
//! - Literals (int, float, string, char, bool, null)
//! - Variable lookups and assignments
//! - Binary and unary operations
//! - Function and method calls
//! - Dereference, address-of operations
//! - Ternary conditional expressions

use crate::codegen::Codegen;
use crate::error::CodegenError;
use axle_ast::{AxleType, Expression, ExpressionKind};
use axle_common::NodeKey;
use inkwell::values::BasicValueEnum;

/// C string null terminator size (required by C string conventions)
const C_STRING_NULL_TERMINATOR: u32 = 1;

/// Format string for printing f64 values with maximum precision
const FMT_F64_PRECISION: &str = "%.15g";

impl<'ctx> Codegen<'ctx> {
    /// Generate LLVM code for an expression.
    pub fn codegen_expression(
        &mut self,
        expr: &Expression,
    ) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        match &expr.kind {
            ExpressionKind::IntLiteral(v) => {
                Ok(self.context.i32_type().const_int(*v as u64, true).into())
            }

            ExpressionKind::FloatLiteral(v) => Ok(self.context.f64_type().const_float(*v).into()),

            ExpressionKind::BoolLiteral(v) => {
                Ok(self.context.bool_type().const_int(*v as u64, false).into())
            }

            ExpressionKind::CharLiteral(c) => {
                // Character as i32 (Unicode codepoint)
                Ok(self
                    .context
                    .i32_type()
                    .const_int(*c as u32 as u64, false)
                    .into())
            }

            ExpressionKind::StringLiteral(s) => self.codegen_string_literal(s),

            ExpressionKind::NullLiteral => Ok(self
                .context
                .ptr_type(Default::default())
                .const_null()
                .into()),

            ExpressionKind::Identifier(name) => self.codegen_identifier(name, expr),

            ExpressionKind::Binary { left, op, right } => {
                self.codegen_binary_op(left, op, right, expr)
            }

            ExpressionKind::Unary { op, operand } => self.codegen_unary_op(op, operand, expr),

            ExpressionKind::Assignment { target, value } => self.codegen_assignment(target, value),

            ExpressionKind::FunctionCall {
                callee,
                args,
                generic_args: _,
            } => self.codegen_function_call(callee, args, expr),

            ExpressionKind::ArrayInit(elements) => self.codegen_array_init(elements, expr),

            ExpressionKind::FieldAccess { object, field } => {
                self.codegen_field_access(object, field, expr)
            }

            ExpressionKind::IndexAccess { object, index } => {
                self.codegen_index_access(object, index, expr)
            }

            ExpressionKind::Dereference(inner) => self.codegen_dereference(inner, expr),

            ExpressionKind::AddressOf(inner) => self.codegen_address_of(inner, expr),

            ExpressionKind::Ternary {
                condition,
                then_expr,
                else_expr,
            } => self.codegen_ternary(condition, then_expr, else_expr, expr),

            // Unimplemented expression kinds — explicitly list to force compile-time errors for new variants
            ExpressionKind::StringInterpolation(_) => Err(CodegenError::Internal {
                message: "String interpolation not yet implemented in codegen".to_string(),
            }),
            ExpressionKind::This => Err(CodegenError::Internal {
                message: "'this' keyword not yet implemented".to_string(),
            }),
            ExpressionKind::SafeFieldAccess { .. } => Err(CodegenError::Internal {
                message: "Safe field access (?.) not yet implemented".to_string(),
            }),
            ExpressionKind::ScopedPath { .. } => Err(CodegenError::Internal {
                message: "Scoped path access not yet implemented".to_string(),
            }),
            ExpressionKind::MethodCall { .. } => Err(CodegenError::Internal {
                message: "Method calls not yet implemented".to_string(),
            }),
            ExpressionKind::Malloc { .. } => Err(CodegenError::Internal {
                message: "malloc() not yet implemented".to_string(),
            }),
            ExpressionKind::New { .. } => Err(CodegenError::Internal {
                message: "new constructor not yet implemented".to_string(),
            }),
            ExpressionKind::Spawn(_) => Err(CodegenError::Internal {
                message: "spawn() not yet implemented".to_string(),
            }),
            ExpressionKind::AsyncBlock(_) => Err(CodegenError::Internal {
                message: "async blocks not yet implemented".to_string(),
            }),
            ExpressionKind::StructInit { .. } => Err(CodegenError::Internal {
                message: "Struct initialization not yet implemented".to_string(),
            }),
            ExpressionKind::TupleInit(_) => Err(CodegenError::Internal {
                message: "Tuple initialization not yet implemented".to_string(),
            }),
            ExpressionKind::Cast { .. } => Err(CodegenError::Internal {
                message: "Type casts not yet implemented".to_string(),
            }),
            ExpressionKind::TypeCheck { .. } => Err(CodegenError::Internal {
                message: "'is' type check not yet implemented".to_string(),
            }),
            ExpressionKind::TypeCheckNot { .. } => Err(CodegenError::Internal {
                message: "'!is' type check not yet implemented".to_string(),
            }),
            ExpressionKind::Lambda { .. } => Err(CodegenError::Internal {
                message: "Lambda expressions not yet implemented".to_string(),
            }),
            ExpressionKind::CompoundAssignment { .. } => Err(CodegenError::Internal {
                message: "Compound assignment (+=, -=, etc.) not yet implemented".to_string(),
            }),
            ExpressionKind::PostIncrement(_) => Err(CodegenError::Internal {
                message: "Post-increment (++) not yet implemented".to_string(),
            }),
            ExpressionKind::PostDecrement(_) => Err(CodegenError::Internal {
                message: "Post-decrement (--) not yet implemented".to_string(),
            }),
            ExpressionKind::PreIncrement(_) => Err(CodegenError::Internal {
                message: "Pre-increment (++) not yet implemented".to_string(),
            }),
            ExpressionKind::PreDecrement(_) => Err(CodegenError::Internal {
                message: "Pre-decrement (--) not yet implemented".to_string(),
            }),
            ExpressionKind::Await { .. } => Err(CodegenError::Internal {
                message: "await not yet implemented".to_string(),
            }),
            ExpressionKind::Match { .. } => Err(CodegenError::Internal {
                message: "Match expressions not yet implemented".to_string(),
            }),
            ExpressionKind::ArenaAllocate { .. } => Err(CodegenError::Internal {
                message: "Arena allocation not yet implemented".to_string(),
            }),
            ExpressionKind::RefcountIncrement { .. } => Err(CodegenError::Internal {
                message: "Refcount increment not yet implemented".to_string(),
            }),
            ExpressionKind::RefcountDecrement { .. } => Err(CodegenError::Internal {
                message: "Refcount decrement not yet implemented".to_string(),
            }),
            ExpressionKind::Error => Err(CodegenError::Internal {
                message: "Expression parsing failed (error node)".to_string(),
            }),
        }
    }

    /// Codegen for variable identifiers - loads from scope.
    fn codegen_identifier(
        &mut self,
        name: &str,
        expr: &Expression,
    ) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        let ptr = self.scope.lookup_required(name, expr.span)?;

        let resolved_type = expr.resolved_type.as_ref().ok_or(CodegenError::Internal {
            message: "Identifier without resolved type".to_string(),
        })?;

        let llvm_type = self.type_mapper.map_type(resolved_type)?;
        self.builder
            .build_load(llvm_type, ptr, name)
            .map_err(|_| CodegenError::LlvmError {
                message: "Failed to load variable value".to_string(),
            })
    }

    fn codegen_string_literal(&mut self, s: &str) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        // Create a global string constant
        if let Some(global) = self.string_constants.get(s) {
            let ptr = global.as_pointer_value();
            let len = self.context.i64_type().const_int(s.len() as u64, false);
            let string_struct = self.context.struct_type(
                &[ptr.get_type().into(), self.context.i64_type().into()],
                false,
            );
            return Ok(string_struct
                .const_named_struct(&[ptr.into(), len.into()])
                .into());
        }

        let bytes = s.as_bytes();
        // +1 for the null terminator required by C string conventions
        let array_type = self
            .context
            .i8_type()
            .array_type(bytes.len() as u32 + C_STRING_NULL_TERMINATOR);
        let global = self.module.add_global(
            array_type,
            None,
            &format!(".str.{}", self.string_constants.len()),
        );
        global.set_initializer(&self.context.const_string(bytes, true));
        global.set_constant(true);

        self.string_constants.insert(s.to_string(), global);

        let ptr = global.as_pointer_value();
        let len = self.context.i64_type().const_int(bytes.len() as u64, false);
        let string_struct = self.context.struct_type(
            &[ptr.get_type().into(), self.context.i64_type().into()],
            false,
        );
        Ok(string_struct
            .const_named_struct(&[ptr.into(), len.into()])
            .into())
    }

    fn codegen_binary_op(
        &mut self,
        left: &Expression,
        op: &axle_ast::expression::BinaryOp,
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

    fn codegen_integer_binary_op(
        &self,
        lhs: BasicValueEnum<'ctx>,
        op: &axle_ast::expression::BinaryOp,
        rhs: BasicValueEnum<'ctx>,
    ) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        use axle_ast::expression::BinaryOp;

        let l = lhs.into_int_value();
        let r = rhs.into_int_value();

        match op {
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
            // Unimplemented integer operators — explicitly list for exhaustiveness
            BinaryOp::And | BinaryOp::Or => Err(CodegenError::Internal {
                message: "Logical operators (&&, ||) not yet implemented for integers".to_string(),
            }),
            BinaryOp::BitAnd => Err(CodegenError::Internal {
                message: "Bitwise AND (&) not yet implemented".to_string(),
            }),
            BinaryOp::BitOr => Err(CodegenError::Internal {
                message: "Bitwise OR (|) not yet implemented".to_string(),
            }),
            BinaryOp::BitXor => Err(CodegenError::Internal {
                message: "Bitwise XOR (^) not yet implemented".to_string(),
            }),
            BinaryOp::ShiftLeft => Err(CodegenError::Internal {
                message: "Left shift (<<) not yet implemented".to_string(),
            }),
            BinaryOp::ShiftRight => Err(CodegenError::Internal {
                message: "Right shift (>>) not yet implemented".to_string(),
            }),
            BinaryOp::Range => Err(CodegenError::Internal {
                message: "Range operator (..) not yet implemented".to_string(),
            }),
        }
    }

    fn codegen_float_binary_op(
        &self,
        lhs: BasicValueEnum<'ctx>,
        op: &axle_ast::expression::BinaryOp,
        rhs: BasicValueEnum<'ctx>,
    ) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        use axle_ast::expression::BinaryOp;

        let l = lhs.into_float_value();
        let r = rhs.into_float_value();

        match op {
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
            // Unimplemented float operators — explicitly list for exhaustiveness
            BinaryOp::Mod => Err(CodegenError::Internal {
                message: "Modulo (%) not yet implemented for floats".to_string(),
            }),
            BinaryOp::Eq
            | BinaryOp::NotEq
            | BinaryOp::Less
            | BinaryOp::LessEq
            | BinaryOp::Greater
            | BinaryOp::GreaterEq => Err(CodegenError::Internal {
                message: "Comparison operators not yet implemented for floats".to_string(),
            }),
            BinaryOp::And | BinaryOp::Or => Err(CodegenError::Internal {
                message: "Logical operators (&&, ||) not yet implemented for floats".to_string(),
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

    /// Codegen for unary operations (negate, logical not, bitwise not).
    fn codegen_unary_op(
        &mut self,
        op: &axle_ast::expression::UnaryOp,
        operand: &Expression,
        _expr: &Expression,
    ) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        use axle_ast::expression::UnaryOp;

        let val = self.codegen_expression(operand)?;

        match op {
            UnaryOp::Negate => {
                let int_val = val.into_int_value();
                self.builder
                    .build_int_neg(int_val, "neg")
                    .map(|v| v.into())
                    .map_err(|_| CodegenError::LlvmError {
                        message: "Failed to build arithmetic negation".to_string(),
                    })
            }
            UnaryOp::LogicalNot => {
                let int_val = val.into_int_value();
                self.builder
                    .build_not(int_val, "lnot")
                    .map(|v| v.into())
                    .map_err(|_| CodegenError::LlvmError {
                        message: "Failed to build logical not".to_string(),
                    })
            }
            UnaryOp::BitNot => {
                let int_val = val.into_int_value();
                self.builder
                    .build_not(int_val, "bnot")
                    .map(|v| v.into())
                    .map_err(|_| CodegenError::LlvmError {
                        message: "Failed to build bitwise not".to_string(),
                    })
            }
        }
    }

    /// Codegen for assignment expressions (target = value).
    fn codegen_assignment(
        &mut self,
        target: &Expression,
        value: &Expression,
    ) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        let val = self.codegen_expression(value)?;

        if let ExpressionKind::Identifier(name) = &target.kind {
            let ptr = self.scope.lookup_required(name, target.span)?;

            self.builder
                .build_store(ptr, val)
                .map_err(|_| CodegenError::LlvmError {
                    message: "Failed to store assigned value".to_string(),
                })?;

            Ok(val)
        } else {
            Err(CodegenError::InvalidMemoryOperation {
                message: "Can only assign to identifiers (MVP limitation)".to_string(),
                span: target.span,
            })
        }
    }

    /// Codegen for function calls (identifier must be a function).
    fn codegen_function_call(
        &mut self,
        callee: &Expression,
        args: &[Expression],
        expr: &Expression,
    ) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        if let ExpressionKind::Identifier(name) = &callee.kind {
            // Handle builtins print/println
            if name == "print" || name == "println" {
                return self.codegen_print_builtin(name, args);
            }

            // Look up function in user-defined functions first, then in runtime functions
            let function = self
                .functions
                .get(name)
                .copied()
                .or_else(|| self.runtime_fns.get(name).copied())
                .ok_or(CodegenError::UndefinedFunction {
                    function_name: name.clone(),
                    span: expr.span,
                })?;

            let arg_values: Result<Vec<_>, _> = args
                .iter()
                .map(|a| self.codegen_expression(a).map(|v| v.into()))
                .collect();
            let arg_values = arg_values?;

            let call_site = self
                .builder
                .build_call(function, &arg_values, "call")
                .map_err(|_| CodegenError::LlvmError {
                    message: "Failed to emit function call".to_string(),
                })?;

            // Functions may return void (no value) or a value
            call_site
                .try_as_basic_value()
                .left()
                .ok_or(CodegenError::LlvmError {
                    message: "Function call returned void but value expected".to_string(),
                })
        } else {
            Err(CodegenError::Internal {
                message: "Only direct function calls supported (MVP limitation)".to_string(),
            })
        }
    }

    /// Emit printf call for print/println builtin.
    fn codegen_print_builtin(
        &mut self,
        builtin_name: &str,
        args: &[Expression],
    ) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        if args.is_empty() {
            return Err(CodegenError::Internal {
                message: "print() requires at least one argument".to_string(),
            });
        }

        if args.len() > 1 {
            return Err(CodegenError::Internal {
                message: "print() takes exactly one argument (MVP)".to_string(),
            });
        }

        let arg = &args[0];
        let arg_value = self.codegen_expression(arg)?;

        // Determine format string and convert argument based on type
        // Look up the type from the type_map using the expression's span
        let arg_type = self
            .type_map
            .get(&NodeKey::new(arg.span.start))
            .cloned()
            .ok_or(CodegenError::Internal {
                message: "print() argument type not resolved in type map".to_string(),
            })?;

        let (format_str, printf_arg, printf_fn_name) = match &arg_type {
            AxleType::I32 => {
                let fmt = self.codegen_string_literal("%d")?;
                (fmt, arg_value, "axle_printf_d")
            }
            AxleType::I64 => {
                let fmt = self.codegen_string_literal("%ld")?;
                (fmt, arg_value, "axle_printf_d")
            }
            AxleType::F32 => {
                let fmt = self.codegen_string_literal("%f")?;
                (fmt, arg_value, "axle_printf_f")
            }
            AxleType::F64 => {
                // Use max precision format for floating-point display
                let fmt = self.codegen_string_literal(FMT_F64_PRECISION)?;
                (fmt, arg_value, "axle_printf_f")
            }
            AxleType::Boolean => {
                let fmt = self.codegen_string_literal("%d")?;
                (fmt, arg_value, "axle_printf_d")
            }
            AxleType::Char => {
                let fmt = self.codegen_string_literal("%c")?;
                (fmt, arg_value, "axle_printf_d")
            }
            AxleType::String => {
                let fmt = self.codegen_string_literal("%s")?;
                let string_ptr = arg_value.into_struct_value();
                let ptr_val = self
                    .builder
                    .build_extract_value(string_ptr, 0, "str_ptr")
                    .map_err(|_| CodegenError::LlvmError {
                        message: "Failed to extract string pointer".to_string(),
                    })?;
                (fmt, ptr_val, "axle_printf_s")
            }
            _ => {
                return Err(CodegenError::Internal {
                    message: format!("print() does not support type {:?}", arg_type),
                });
            }
        };

        // Extract format string pointer from struct (first field)
        let format_struct = format_str.into_struct_value();
        let format_ptr = self
            .builder
            .build_extract_value(format_struct, 0, "fmt_ptr")
            .map_err(|_| CodegenError::LlvmError {
                message: "Failed to extract format string pointer".to_string(),
            })?;

        // Get the appropriate printf function and call it
        let printf_fn =
            self.runtime_fns
                .get(printf_fn_name)
                .copied()
                .ok_or(CodegenError::Internal {
                    message: format!("{} runtime function not declared", printf_fn_name),
                })?;

        self.builder
            .build_call(
                printf_fn,
                &[format_ptr.into(), printf_arg.into()],
                "axle_printf_call",
            )
            .map_err(|_| CodegenError::LlvmError {
                message: "Failed to emit printf call".to_string(),
            })?;

        // Handle newline for println
        if builtin_name == "println" {
            let printf_0_fn =
                self.runtime_fns
                    .get("axle_printf_0")
                    .copied()
                    .ok_or(CodegenError::Internal {
                        message: "axle_printf_0 runtime function not declared".to_string(),
                    })?;

            let newline_fmt = self.codegen_string_literal("\n")?;
            let newline_struct = newline_fmt.into_struct_value();
            let newline_ptr = self
                .builder
                .build_extract_value(newline_struct, 0, "nl_ptr")
                .map_err(|_| CodegenError::LlvmError {
                    message: "Failed to extract newline pointer".to_string(),
                })?;

            self.builder
                .build_call(printf_0_fn, &[newline_ptr.into()], "axle_printf_nl")
                .map_err(|_| CodegenError::LlvmError {
                    message: "Failed to emit printf_0 newline call".to_string(),
                })?;
        }

        // print/println return void, but we're in an expression context expecting a value
        // Return a dummy i32(0) that won't be used
        Ok(self.context.i32_type().const_int(0, false).into())
    }

    fn codegen_array_init(
        &mut self,
        _elements: &[Expression],
        _expr: &Expression,
    ) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        Err(CodegenError::Internal {
            message: "Array initialization not yet implemented".to_string(),
        })
    }

    fn codegen_field_access(
        &mut self,
        _object: &Expression,
        _field: &str,
        _expr: &Expression,
    ) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        Err(CodegenError::Internal {
            message: "Field access not yet implemented".to_string(),
        })
    }

    fn codegen_index_access(
        &mut self,
        _object: &Expression,
        _index: &Expression,
        _expr: &Expression,
    ) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        Err(CodegenError::Internal {
            message: "Index access not yet implemented".to_string(),
        })
    }

    fn codegen_dereference(
        &mut self,
        inner: &Expression,
        expr: &Expression,
    ) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        let ptr = self.codegen_expression(inner)?;

        let inner_type = expr.resolved_type.as_ref().ok_or(CodegenError::Internal {
            message: "Dereference without resolved type".to_string(),
        })?;

        let llvm_type = self.type_mapper.map_type(inner_type)?;
        self.builder
            .build_load(llvm_type, ptr.into_pointer_value(), "deref")
            .map_err(|_| CodegenError::LlvmError {
                message: "Failed to dereference pointer".to_string(),
            })
    }

    /// Codegen for address-of operator (&expr).
    fn codegen_address_of(
        &mut self,
        inner: &Expression,
        expr: &Expression,
    ) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        if let ExpressionKind::Identifier(name) = &inner.kind {
            let ptr = self.scope.lookup_required(name, inner.span)?;
            Ok(ptr.into())
        } else {
            Err(CodegenError::InvalidMemoryOperation {
                message: "Can only take address of identifiers (MVP limitation)".to_string(),
                span: expr.span,
            })
        }
    }

    fn codegen_ternary(
        &mut self,
        condition: &Expression,
        then_expr: &Expression,
        else_expr: &Expression,
        _expr: &Expression,
    ) -> Result<BasicValueEnum<'ctx>, CodegenError> {
        let cond = self.codegen_expression(condition)?;
        let then_val = self.codegen_expression(then_expr)?;
        let else_val = self.codegen_expression(else_expr)?;

        let cond_bool = cond.into_int_value();

        self.builder
            .build_select(cond_bool, then_val, else_val, "ternary")
            .map_err(|_| CodegenError::LlvmError {
                message: "Failed to build ternary select".to_string(),
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axle_ast::types::AxleType;
    use axle_ast::{Expression, ExpressionKind};
    use axle_common::Span;
    use inkwell::context::Context;

    /// Test that integer literals can be evaluated.
    #[test]
    fn test_codegen_integer_literal() {
        let context = Box::leak(Box::new(Context::create()));
        let mut codegen = Codegen::new(context, "test");

        let expr =
            Expression::with_type(ExpressionKind::IntLiteral(42), Span::dummy(), AxleType::I32);

        let result = codegen.codegen_expression(&expr);
        assert!(result.is_ok());
    }

    /// Test that float literals can be evaluated.
    #[test]
    fn test_codegen_float_literal() {
        let context = Box::leak(Box::new(Context::create()));
        let mut codegen = Codegen::new(context, "test");

        let expr = Expression::with_type(
            ExpressionKind::FloatLiteral(3.14),
            Span::dummy(),
            AxleType::F64,
        );

        let result = codegen.codegen_expression(&expr);
        assert!(result.is_ok());
    }

    /// Test that boolean literals can be evaluated.
    #[test]
    fn test_codegen_bool_literal() {
        let context = Box::leak(Box::new(Context::create()));
        let mut codegen = Codegen::new(context, "test");

        let expr = Expression::with_type(
            ExpressionKind::BoolLiteral(true),
            Span::dummy(),
            AxleType::Boolean,
        );

        let result = codegen.codegen_expression(&expr);
        assert!(result.is_ok());
    }
}
