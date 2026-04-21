//! Placeholder lowerings for HIR variants that need runtime
//! support (strings, concurrency, RTTI, lambdas, exceptions).
//!
//! Each of these compiles to a semantically-vapid but
//! LLVM-verifies-clean value so the rest of the dispatcher
//! stays exhaustive. The real lowering needs the runtime
//! library linked in — that's a dedicated phase after the
//! scaffolding is done.

use super::HirCodegen;
use crate::abi_resolver::AbiResolver;
use crate::error::CodegenError;
use axle_common::abi::{fn_name, symbol};
use axle_hir::stdlib_metadata::InternalRole;
use axle_hir::{HirExpr, HirType};
use crate::labels;
use inkwell::types::BasicMetadataTypeEnum;
use inkwell::values::BasicValueEnum;

/// `RefcountInc(e)` — emit `axle_refcount_increment(ptr)` then return the
/// pointer value unchanged. The runtime increments the `AtomicU64` strong
/// count in the header that precedes the user allocation.
pub(super) fn refcount_inc<'ctx, 'hir>(
    cg: &mut HirCodegen<'ctx, 'hir>,
    inner: &HirExpr,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let val = cg.lower_expr(inner)?;
    let sym = AbiResolver::new(&cg.stdlib_meta).resolve_runtime(fn_name::REFCOUNT_INCREMENT);
    let ptr_ty = cg.context.ptr_type(inkwell::AddressSpace::default());
    let fn_val = match cg.module.get_function(&sym) {
        Some(f) => f,
        None => {
            let ft = cg.context.void_type().fn_type(
                &[BasicMetadataTypeEnum::PointerType(ptr_ty)],
                false,
            );
            cg.module.add_function(&sym, ft, None)
        }
    };
    cg.builder.build_call(fn_val, &[val.into()], labels::LL_REFCOUNT_INC)?;
    Ok(val)
}

/// `RefcountDec(e)` — emit `axle_refcount_decrement(ptr)` then return the
/// pointer unchanged. The runtime decrements the strong count; when it
/// reaches zero the caller is responsible for running the destructor and
/// calling `axle_shared_free` (drop insertion, a later pass). For now we
/// surface the side-effecting call so the count is correct at runtime.
pub(super) fn refcount_dec<'ctx, 'hir>(
    cg: &mut HirCodegen<'ctx, 'hir>,
    inner: &HirExpr,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    let val = cg.lower_expr(inner)?;
    let sym = AbiResolver::new(&cg.stdlib_meta).resolve_runtime(fn_name::REFCOUNT_DECREMENT);
    let ptr_ty = cg.context.ptr_type(inkwell::AddressSpace::default());
    let fn_val = match cg.module.get_function(&sym) {
        Some(f) => f,
        None => {
            let ft = cg.context.i32_type().fn_type(
                &[BasicMetadataTypeEnum::PointerType(ptr_ty)],
                false,
            );
            cg.module.add_function(&sym, ft, None)
        }
    };
    cg.builder.build_call(fn_val, &[val.into()], labels::LL_REFCOUNT_DEC)?;
    Ok(val)
}

/// `a..b` / `a..=b` — today returns `i8 0` (Unit placeholder).
/// Once `Range<T>` is backed by a stdlib struct, this will lower
/// to an alloca + field stores.
pub(super) fn range_binary<'ctx, 'hir>(
    cg: &mut HirCodegen<'ctx, 'hir>,
    lo: &HirExpr,
    hi: &HirExpr,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    // Evaluate both endpoints for side effects.
    let _ = cg.lower_expr(lo)?;
    let _ = cg.lower_expr(hi)?;
    Ok(cg.context.i8_type().const_zero().into())
}

/// `"a" + "b"` / interpolation — audit §9.3 Class 3 lowering.
///
/// Reduces to repeated calls to
/// `__axle_stdlib_io___string_concat(a, b) -> AxleString`
/// (the symbol exported from `crates/axle_stdlib/native/io.rs` in
/// S.3). For more than two parts we fold left-to-right so a chain
/// of string additions compiles to one call per `+` — matches the
/// shape a user's `"a" + "b" + "c"` would produce.
///
/// An empty `parts` slice produces a null pointer as the "empty
/// string" placeholder; callers who care about identity-empty
/// should rely on the Axle-level `""` literal instead.
pub(super) fn string_concat<'ctx, 'hir>(
    cg: &mut HirCodegen<'ctx, 'hir>,
    parts: &[HirExpr],
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    if parts.is_empty() {
        return Ok(cg
            .context
            .ptr_type(inkwell::AddressSpace::default())
            .const_null()
            .into());
    }
    let mut acc = cg.lower_expr(&parts[0])?;
    for rest in &parts[1..] {
        let next = cg.lower_expr(rest)?;
        acc = emit_string_concat_pair(cg, acc, next)?;
    }
    Ok(acc)
}

/// Declare (idempotent) + call the runtime's
/// `__axle_stdlib_io___string_concat`. The FFI uses a simpler
/// signature than the `AxleString` struct-pair from §8.3:
/// `(i8*, i8*) -> i8*`. Reason: the HIR typer flattens
/// `HirType::String` to an opaque pointer in `types.rs::map`,
/// and the rest of the HIR codegen threads that shape through;
/// the `AxleString` 16-byte struct representation only re-emerges
/// on the Rust side of the ABI. The Rust `#[axle_native]` impl
/// has to be ABI-compatible with this flat form (follow-up
/// commit: refit `__axle_stdlib_io___string_concat` on the Rust
/// side to take / return plain `*const u8` once string length
/// plumbing lands on the HIR side). Until then this is the
/// minimal shape that lets the HIR codegen emit a verifying call
/// to a runtime FFI symbol.
fn emit_string_concat_pair<'ctx, 'hir>(
    cg: &mut HirCodegen<'ctx, 'hir>,
    a: BasicValueEnum<'ctx>,
    b: BasicValueEnum<'ctx>,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    // Audit §9.3 / V3 Phase 4 — route through AbiResolver so a custom
    // stdlib can override the symbol via StdlibMetadata::internal_functions.
    let ffi_name = AbiResolver::new(&cg.stdlib_meta)
        .resolve_internal(InternalRole::StringConcat)?;
    let ptr_ty = cg.context.ptr_type(inkwell::AddressSpace::default());

    let fn_val = match cg.module.get_function(&ffi_name) {
        Some(f) => f,
        None => {
            let fn_type = ptr_ty.fn_type(
                &[
                    BasicMetadataTypeEnum::PointerType(ptr_ty),
                    BasicMetadataTypeEnum::PointerType(ptr_ty),
                ],
                false,
            );
            cg.module.add_function(&ffi_name, fn_type, None)
        }
    };

    let call = cg
        .builder
        .build_call(fn_val, &[a.into(), b.into()], labels::LL_STR_CONCAT)?;
    call.try_as_basic_value()
        .left()
        .ok_or_else(|| CodegenError::Internal {
            message: "string_concat runtime call returned void — expected ptr".into(),
        })
}

/// `spawn e` — concurrency not yet lowered (audit V3 Phase 9).
///
/// Returning a silent null would let concurrency-heavy programs compile
/// and silently produce wrong results. An explicit error is surfaced
/// instead so callers know the feature boundary.
pub(super) fn spawn<'ctx, 'hir>(
    _cg: &mut HirCodegen<'ctx, 'hir>,
    _inner: &HirExpr,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    Err(CodegenError::Unsupported {
        feature: "spawn — concurrency lowering not yet implemented (Phase 11)".into(),
    })
}

/// `async { block }` — async blocks not yet lowered (audit V3 Phase 9).
pub(super) fn async_block<'ctx, 'hir>(
    _cg: &mut HirCodegen<'ctx, 'hir>,
    _block: &axle_hir::HirBlock,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    Err(CodegenError::Unsupported {
        feature: "async block — concurrency lowering not yet implemented (Phase 11)".into(),
    })
}

/// `future.await` — await not yet lowered (audit V3 Phase 9).
pub(super) fn await_expr<'ctx, 'hir>(
    _cg: &mut HirCodegen<'ctx, 'hir>,
    _future: &HirExpr,
    _timeout: Option<&HirExpr>,
    _result_ty: &HirType,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    Err(CodegenError::Unsupported {
        feature: "await — concurrency lowering not yet implemented (Phase 11)".into(),
    })
}

/// `x is T` — RTTI not yet implemented; returns `Unsupported` so callers
/// cannot silently depend on a wrong `false` result.
pub(super) fn type_check<'ctx, 'hir>(
    _cg: &HirCodegen<'ctx, 'hir>,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    Err(CodegenError::Unsupported {
        feature: "is-check (RTTI) — vtable lowering not yet implemented".into(),
    })
}

/// `match value { arm... }` — chained-compare lowering for literal
/// patterns (audit §5.1 + C.HIR.10e). For each arm we evaluate the
/// pattern as a constant (integer/bool literal today), compare
/// against the scrutinee, and branch to the arm's body on match.
/// Fall-through reaches a default block that returns a zero of
/// the result type (mirrors the legacy match's behaviour when no
/// arm matches).
///
/// Today only `Pattern::Literal(IntLiteral)`, `Pattern::Literal(BoolLiteral)`
/// and `Pattern::Wildcard` are honoured; variant / range / or /
/// binding patterns fall through to the default. Full pattern
/// algebra lands once enum variant lowering is in.
pub(super) fn match_expr<'ctx, 'hir>(
    cg: &mut HirCodegen<'ctx, 'hir>,
    scrutinee: &HirExpr,
    arms: &[axle_hir::HirMatchArm],
    result_ty: &HirType,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    use axle_ast::expression::ExpressionKind as Ast;
    use axle_ast::Pattern;

    let scrutinee_val = cg.lower_expr(scrutinee)?;
    let llvm_result_ty = cg.type_mapper.map(result_ty)?;

    let current_fn = cg
        .builder
        .get_insert_block()
        .and_then(|b| b.get_parent())
        .ok_or_else(|| CodegenError::Internal {
            message: "match_expr: builder has no enclosing function".into(),
        })?;

    let merge_bb = cg.context.append_basic_block(current_fn, labels::LL_MATCH_MERGE);
    let merge_alloca = cg
        .builder
        .build_alloca(llvm_result_ty, labels::LL_MATCH_SLOT)
        ?;
    cg.builder
        .build_store(merge_alloca, cg.zero_of(llvm_result_ty))
        ?;

    for (i, arm) in arms.iter().enumerate() {
        let arm_body_bb = cg
            .context
            .append_basic_block(current_fn, &labels::ll_match_arm(i));
        let next_bb = cg
            .context
            .append_basic_block(current_fn, &labels::ll_match_next(i));

        // Pattern → predicate.
        let matches: inkwell::values::IntValue<'ctx> = match &arm.pattern {
            Pattern::Wildcard | Pattern::Binding(_) => cg.context.bool_type().const_int(1, false),
            Pattern::Literal(expr) => match &expr.kind {
                Ast::IntLiteral(n) => {
                    let sv = scrutinee_val.into_int_value();
                    let lit = sv.get_type().const_int(*n as u64, true);
                    cg.builder
                        .build_int_compare(inkwell::IntPredicate::EQ, sv, lit, labels::LL_MATCH_EQ)
                        ?
                }
                Ast::BoolLiteral(b) => {
                    let sv = scrutinee_val.into_int_value();
                    let lit = sv.get_type().const_int(*b as u64, false);
                    cg.builder
                        .build_int_compare(inkwell::IntPredicate::EQ, sv, lit, labels::LL_MATCH_EQ)
                        ?
                }
                Ast::CharLiteral(c) => {
                    let sv = scrutinee_val.into_int_value();
                    let lit = sv.get_type().const_int(*c as u64, false);
                    cg.builder
                        .build_int_compare(inkwell::IntPredicate::EQ, sv, lit, labels::LL_MATCH_EQ)
                        ?
                }
                _ => cg.context.bool_type().const_int(0, false),
            },
            // Variant / Range / Or patterns not yet implemented —
            // they fall through to the next arm.
            _ => cg.context.bool_type().const_int(0, false),
        };

        cg.builder
            .build_conditional_branch(matches, arm_body_bb, next_bb)
            ?;

        // Arm body: evaluate, store, branch to merge.
        cg.builder.position_at_end(arm_body_bb);
        let body_val = cg.lower_expr(&arm.body)?;
        cg.builder
            .build_store(merge_alloca, body_val)
            ?;
        cg.builder
            .build_unconditional_branch(merge_bb)
            ?;

        // Continue pattern cascade in the next block.
        cg.builder.position_at_end(next_bb);
    }

    // Fall-through: no arm matched. Leave the pre-initialized zero
    // in the slot and branch to merge.
    cg.builder
        .build_unconditional_branch(merge_bb)
        ?;

    cg.builder.position_at_end(merge_bb);
    cg.builder
        .build_load(llvm_result_ty, merge_alloca, labels::LL_MATCH_VAL)
        .map_err(Into::into)
}


/// `Lambda(LambdaId)` — placeholder: return a null pointer.
/// Real lambda lowering walks `HirProgram.lambdas[id]` and emits
/// an LLVM function plus a closure struct.
/// Lambda expressions not yet lowered (audit V3 Phase 9).
///
/// A silent null pointer here would be indistinguishable from a valid
/// function pointer at runtime, hiding the missing feature.
pub(super) fn lambda<'ctx, 'hir>(
    _cg: &HirCodegen<'ctx, 'hir>,
) -> Result<BasicValueEnum<'ctx>, CodegenError> {
    Err(CodegenError::Unsupported {
        feature: "lambda — closure lowering not yet implemented".into(),
    })
}

/// `free(expr)` statement — emits a real `free(ptr)` call to the
/// libc FFI symbol (audit §7 + C.HIR.10d). Declaration is
/// idempotent; any non-pointer operand is coerced to a pointer
/// via `HirType::map` (pointer-shaped HIR types all lower to the
/// opaque LLVM ptr anyway).
pub(super) fn free_stmt<'ctx, 'hir>(
    cg: &mut HirCodegen<'ctx, 'hir>,
    operand: &HirExpr,
) -> Result<(), CodegenError> {
    let v = cg.lower_expr(operand)?;
    let ptr_ty = cg.context.ptr_type(inkwell::AddressSpace::default());
    let free_fn = match cg.module.get_function(fn_name::FREE) {
        Some(f) => f,
        None => {
            let fn_type = cg.context.void_type().fn_type(
                &[inkwell::types::BasicMetadataTypeEnum::PointerType(ptr_ty)],
                false,
            );
            cg.module.add_function(fn_name::FREE, fn_type, None)
        }
    };
    let arg = match v {
        inkwell::values::BasicValueEnum::PointerValue(p) => p,
        other => {
            return Err(CodegenError::Internal {
                message: format!(
                    "free operand is not a pointer — got {:?}; sema should have rejected this",
                    other.get_type()
                ),
            });
        }
    };
    cg.builder
        .build_call(free_fn, &[arg.into()], labels::LL_FREE_CALL)
        ?;
    Ok(())
}

/// `throw expr` — emits a real `axle_throw(exc)` runtime call
/// followed by an `unreachable` (audit §7 + C.HIR.10f). The
/// runtime is responsible for unwinding to the enclosing
/// try/catch landing pad. For now the HIR codegen emits the
/// call and terminates the block; proper landing-pad wiring
/// lands with C.HIR.10f's extension for try-catch.
pub(super) fn throw_stmt<'ctx, 'hir>(
    cg: &mut HirCodegen<'ctx, 'hir>,
    value: &HirExpr,
) -> Result<(), CodegenError> {
    let v = cg.lower_expr(value)?;
    let ptr_ty = cg.context.ptr_type(inkwell::AddressSpace::default());
    let throw_fn = match cg.module.get_function(symbol::THROW) {
        Some(f) => f,
        None => {
            let fn_type = cg.context.void_type().fn_type(
                &[inkwell::types::BasicMetadataTypeEnum::PointerType(ptr_ty)],
                false,
            );
            cg.module.add_function(symbol::THROW, fn_type, None)
        }
    };
    let arg = match v {
        inkwell::values::BasicValueEnum::PointerValue(p) => p,
        other => {
            return Err(CodegenError::Internal {
                message: format!(
                    "throw operand is not a pointer — got {:?}; sema should have rejected this",
                    other.get_type()
                ),
            });
        }
    };
    cg.builder
        .build_call(throw_fn, &[arg.into()], labels::LL_THROW_CALL)
        ?;
    cg.builder.build_unreachable()?;
    Ok(())
}

/// `synchronized (lock) { body }` — wrap `body` in paired
/// `axle_mutex_lock(lock)` / `axle_mutex_unlock(lock)` calls from
/// axle_runtime::mutex. Audit V4 §18 Phase H.4.
///
/// If `lock` is `None` (Axle grammar allows `synchronized { body }`),
/// we emit a null pointer key — the runtime tolerates a shared "all
/// null-keyed bodies" critical section, which matches the common
/// "implicit this" interpretation.
pub(super) fn synchronized_stmt<'ctx, 'hir>(
    cg: &mut HirCodegen<'ctx, 'hir>,
    lock: Option<&HirExpr>,
    body: &axle_hir::HirBlock,
) -> Result<(), CodegenError> {
    let lock_val = match lock {
        Some(l) => cg.lower_expr(l)?,
        None => cg
            .context
            .ptr_type(inkwell::AddressSpace::default())
            .const_null()
            .into(),
    };
    let lock_ptr = cg.as_ptr_or_spill(lock_val, "sync.lock")?;
    declare_and_call_mutex(cg, symbol::MUTEX_LOCK, lock_ptr)?;
    // Body is lowered between the two mutex calls. If the body itself
    // returns/throws, the unlock is NOT emitted — this matches Go-style
    // semantics and defer is the idiomatic way to guarantee release.
    super::stmt::lower_block(cg, body)?;
    if !cg.current_block_is_terminated() {
        declare_and_call_mutex(cg, symbol::MUTEX_UNLOCK, lock_ptr)?;
    }
    Ok(())
}

/// Declare (idempotently) and invoke a runtime mutex primitive with a
/// single pointer argument. Used by `synchronized_stmt`.
fn declare_and_call_mutex<'ctx, 'hir>(
    cg: &mut HirCodegen<'ctx, 'hir>,
    sym: &str,
    lock_ptr: inkwell::values::PointerValue<'ctx>,
) -> Result<(), CodegenError> {
    let ptr_ty = cg.context.ptr_type(inkwell::AddressSpace::default());
    let fn_val = match cg.module.get_function(sym) {
        Some(f) => f,
        None => {
            let fn_type = cg
                .context
                .void_type()
                .fn_type(&[inkwell::types::BasicMetadataTypeEnum::PointerType(ptr_ty)], false);
            cg.module.add_function(sym, fn_type, None)
        }
    };
    cg.builder.build_call(fn_val, &[lock_ptr.into()], "sync.call")?;
    Ok(())
}

/// `super(args)` inside a derived-class constructor. Resolves the
/// base class via `cg.class_bases[cg.current_class]`, then calls
/// `Base::__ctor(self, args…)`.
///
/// Produces `CodegenError::Unsupported` when the enclosing class
/// can't be determined, when there's no base class, or when the
/// base class has no registered constructor — each a different
/// contract violation that sema should have caught earlier.
/// Audit V4 §18 Phase H.5.
pub(super) fn super_call<'ctx, 'hir>(
    cg: &mut HirCodegen<'ctx, 'hir>,
    args: &[HirExpr],
) -> Result<(), CodegenError> {
    let Some(class_id) = cg.current_class else {
        return Err(CodegenError::Unsupported {
            feature: "super(...) outside of a class method (no enclosing class)".into(),
        });
    };
    let Some(&Some(base_id)) = cg.class_bases.get(&class_id) else {
        return Err(CodegenError::Unsupported {
            feature: "super(...) in a class with no base".into(),
        });
    };
    let Some(&ctor_idx) = cg.constructors.get(&base_id) else {
        return Err(CodegenError::Unsupported {
            feature: format!("super(...): base class TypeId({}) has no constructor", base_id),
        });
    };
    let base_ctor = cg.functions[ctor_idx];

    // Resolve `self` — the first param of the enclosing function.
    let self_param_id = cg.current_this.ok_or_else(|| CodegenError::Internal {
        message: "super(...) called outside a method/ctor — current_this missing".into(),
    })?;
    let self_ptr = cg
        .params
        .get(&self_param_id)
        .copied()
        .ok_or_else(|| CodegenError::Internal {
            message: format!("super(...): self ParamId({}) not bound", self_param_id),
        })?;
    let ptr_ty = cg.context.ptr_type(inkwell::AddressSpace::default());
    let self_val = cg.builder.build_load(ptr_ty, self_ptr, "super.self")?;

    // Lower the caller-supplied args and prepend `self`.
    let mut lowered: Vec<inkwell::values::BasicMetadataValueEnum<'ctx>> =
        Vec::with_capacity(args.len() + 1);
    lowered.push(self_val.into());
    for a in args {
        lowered.push(cg.lower_expr(a)?.into());
    }
    cg.builder
        .build_call(base_ctor, &lowered, "super.ctor")?;
    Ok(())
}

/// Maximum jmp_buf byte size across supported platforms — Linux
/// x86_64 ~200, Windows MSVC ~256, macOS ~192. 512 gives generous
/// headroom; the actual layout is opaque to the runtime shim.
const JMP_BUF_BYTES: u32 = 512;

/// `try { try_block } catch (T name) { body } …` — setjmp/longjmp
/// landing pads, audit V4 §18 Phase H.6.2.
///
/// Emits:
/// ```text
///   %jb = alloca [JMP_BUF_BYTES x i8]
///   %rv = call i32 @axle_try_enter(ptr %jb)
///   %is_normal = icmp eq i32 %rv, 0
///   br i1 %is_normal, label %try.body, label %try.catch
/// try.body:
///   ; body …
///   call void @axle_try_leave(ptr %jb)
///   br label %try.merge
/// try.catch:
///   %exc = call ptr @axle_current_exception()
///   ; Bind %exc to the first clause's local, clear the exception,
///   ; lower the clause body, then branch to merge. MVP dispatch:
///   ; first clause wins — proper type matching lands with RTTI.
///   call void @axle_clear_exception()
///   ; … catch body …
///   br label %try.merge
/// try.merge:
/// ```
///
/// MVP caveats:
/// - Type dispatch between multiple `catch` clauses isn't implemented;
///   the first clause receives the exception unconditionally.
/// - `longjmp` skips Rust destructors between enter and throw, but
///   Axle's compiled code has no implicit RAII so this is OK today.
pub(super) fn try_catch_stmt<'ctx, 'hir>(
    cg: &mut HirCodegen<'ctx, 'hir>,
    try_block: &axle_hir::HirBlock,
    catches: &[axle_hir::HirCatchClause],
) -> Result<(), CodegenError> {
    let function = cg
        .builder
        .get_insert_block()
        .and_then(|b| b.get_parent())
        .ok_or_else(|| CodegenError::Internal {
            message: "try/catch codegen: no enclosing function".into(),
        })?;

    // 1) Allocate the opaque jmp_buf.
    let i8_ty = cg.context.i8_type();
    let jb_ty = i8_ty.array_type(JMP_BUF_BYTES);
    let jb = cg.builder.build_alloca(jb_ty, "try.jb")?;

    // 2) call axle_try_enter(jb) → i32
    let ptr_ty = cg.context.ptr_type(inkwell::AddressSpace::default());
    let enter_fn = declare_runtime_fn(
        cg,
        symbol::TRY_ENTER,
        cg.context.i32_type().fn_type(
            &[inkwell::types::BasicMetadataTypeEnum::PointerType(ptr_ty)],
            false,
        ),
    );
    let rv_call = cg
        .builder
        .build_call(enter_fn, &[jb.into()], "try.rv")?;
    let rv = rv_call
        .try_as_basic_value()
        .left()
        .ok_or_else(|| CodegenError::Internal {
            message: "axle_try_enter returned void".into(),
        })?
        .into_int_value();
    let zero = cg.context.i32_type().const_int(0, false);
    let is_normal = cg.builder.build_int_compare(
        inkwell::IntPredicate::EQ,
        rv,
        zero,
        "try.isnormal",
    )?;

    // 3) Branch to try.body (normal) or try.catch (thrown).
    let body_bb = cg.context.append_basic_block(function, "try.body");
    let catch_bb = cg.context.append_basic_block(function, "try.catch");
    let merge_bb = cg.context.append_basic_block(function, "try.merge");
    cg.builder
        .build_conditional_branch(is_normal, body_bb, catch_bb)?;

    // 4) Try body. If it runs to completion, leave the jmp_buf on the
    //    stack via axle_try_leave and fall through to merge.
    cg.builder.position_at_end(body_bb);
    super::stmt::lower_block(cg, try_block)?;
    if !cg.current_block_is_terminated() {
        let leave_fn = declare_runtime_fn(
            cg,
            symbol::TRY_LEAVE,
            cg.context.void_type().fn_type(
                &[inkwell::types::BasicMetadataTypeEnum::PointerType(ptr_ty)],
                false,
            ),
        );
        cg.builder
            .build_call(leave_fn, &[jb.into()], "try.leave")?;
        cg.builder.build_unconditional_branch(merge_bb)?;
    }

    // 5) Catch dispatcher. MVP: bind the exception pointer to the
    //    first clause's local and lower its body. Proper type-based
    //    dispatch requires RTTI and is deferred.
    cg.builder.position_at_end(catch_bb);
    let curr_fn = declare_runtime_fn(
        cg,
        symbol::CURRENT_EXCEPTION,
        ptr_ty.fn_type(&[], false),
    );
    let exc_call = cg
        .builder
        .build_call(curr_fn, &[], "try.exc")?;
    let exc_ptr = exc_call
        .try_as_basic_value()
        .left()
        .ok_or_else(|| CodegenError::Internal {
            message: "axle_current_exception returned void".into(),
        })?
        .into_pointer_value();

    if let Some(first) = catches.first() {
        // Allocate storage for the catch local and store the pointer.
        let local_ptr_ty = cg.context.ptr_type(inkwell::AddressSpace::default());
        let alloca = cg
            .builder
            .build_alloca(local_ptr_ty, &first.variable_name)?;
        cg.builder.build_store(alloca, exc_ptr)?;
        cg.locals.insert(first.variable.0, alloca);

        // Clear the runtime's current-exception slot so a subsequent
        // clean path doesn't re-observe it.
        let clear_fn = declare_runtime_fn(
            cg,
            symbol::CLEAR_EXCEPTION,
            cg.context.void_type().fn_type(&[], false),
        );
        cg.builder
            .build_call(clear_fn, &[], "try.clear")?;

        super::stmt::lower_block(cg, &first.body)?;
        if !cg.current_block_is_terminated() {
            cg.builder.build_unconditional_branch(merge_bb)?;
        }
    } else {
        // No catch clauses — rethrow (equivalent to a fall-through).
        let throw_fn = declare_runtime_fn(
            cg,
            symbol::THROW,
            cg.context
                .void_type()
                .fn_type(&[inkwell::types::BasicMetadataTypeEnum::PointerType(ptr_ty)], false),
        );
        cg.builder
            .build_call(throw_fn, &[exc_ptr.into()], "try.rethrow")?;
        cg.builder.build_unreachable()?;
    }

    // 6) Continue after the try/catch.
    cg.builder.position_at_end(merge_bb);
    Ok(())
}

/// Declare a runtime function at most once per module. Runtime ABI
/// symbols are straight C functions, so there's no mangling to do.
fn declare_runtime_fn<'ctx, 'hir>(
    cg: &HirCodegen<'ctx, 'hir>,
    symbol: &str,
    fn_ty: inkwell::types::FunctionType<'ctx>,
) -> inkwell::values::FunctionValue<'ctx> {
    if let Some(f) = cg.module.get_function(symbol) {
        return f;
    }
    cg.module.add_function(symbol, fn_ty, None)
}

#[cfg(test)]
mod tests {
    use super::super::compile_hir_to_module;
    use axle_common::abi::{fn_name, mod_path, stdlib_symbol};
    use axle_common::Span;
    use axle_hir::{
        FunctionId, HirBlock, HirExpr, HirExprKind, HirFunction, HirNodeId, HirProgram, HirStmt,
        HirStmtKind, HirType,
    };
    use inkwell::context::Context;

    fn str_literal(id: u32) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::String,
            HirExprKind::StringLiteral(axle_hir::StringId::new(id)),
        )
    }

    #[test]
    fn string_concat_declares_runtime_ffi_symbol() {
        // fn f() : string { return "a" + "b"; } — the HIR
        // `StringConcat` node must emit an extern declaration for
        // `__axle_stdlib_io___string_concat` and a call to it.
        let ctx = Context::create();
        let concat = HirExpr::new(
            HirNodeId::new(0),
            Span::dummy(),
            HirType::String,
            HirExprKind::StringConcat {
                parts: vec![str_literal(0), str_literal(1)],
            },
        );
        let f = HirFunction {
            id: FunctionId::new(0),
            name: "f".into(),
            params: vec![],
            return_type: HirType::String,
            body: HirBlock::new(
                vec![HirStmt::new(
                    HirStmtKind::Return(Some(concat)),
                    Span::dummy(),
                )],
                Span::dummy(),
            ),
            throws: vec![],
            is_async: false,
            is_native: false,
            locals: vec![],
            span: Span::dummy(),
        };
        let mut hir = HirProgram::new();
        hir.strings = vec!["a".into(), "b".into()];
        hir.push_function(f);

        let module = compile_hir_to_module(&hir, &ctx, "t").unwrap();
        // The runtime symbol must be declared as an extern — its
        // name is whatever the shared mangler produces for
        // `std/io::__string_concat`.
        let expected =
            stdlib_symbol::mangle(mod_path::IO, fn_name::STRING_CONCAT_INTERNAL);
        assert!(
            module.get_function(&expected).is_some(),
            "string_concat lowering must declare `{}`",
            expected
        );
        module.verify().unwrap();
    }
}
