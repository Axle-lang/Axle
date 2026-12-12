//! The root, the carrier, and what they answer with.
//!
//! [`Context`](Context) is what a back end holds instead of LLVM's: it
//! opens a module, opens a [`Builder`](Builder), and answers the type
//! family. A builder's `ir()` is the only way to a
//! [`FnBuilder`](FnBuilder), which is the one type a lowerer then holds.
//!
//! Everything the carrier hands back is a value carrying what a caller would
//! otherwise have to remember — a [`Block`](Block) it can only emit into,
//! an [`Addr`](Addr) that knows its pointee, a [`Cond`](Cond) that is
//! an `i1`, a [`PhiSeal`](PhiSeal) that must be closed.
//!
//! The values themselves are here too, each naming what it is rather than the
//! enum LLVM sorts it into: a [`Value`](Value) of a kind not yet narrowed,
//! the six kinds it narrows to, the [`Function`](Function) and
//! [`Global`](Global) a module defines, and — for what an attribute or a
//! metadata node attaches to — an [`Instruction`](Instruction) or a
//! [`CallSite`](CallSite).

pub(crate) mod context;
pub(crate) mod identity;

pub use crate::builder::{
    Addr, Array, Block, CallSite, Cond, ElemGep, Float, FloatOperand, FnBuilder, FromValue,
    Function, Global, Instruction, Int, IntOperand, IrError, IrResult, PhiSeal, Pointer, Struct,
    Value, Vector,
};
pub use context::{Builder, Context};
// The identities a cache keys on: LLVM gives an instruction no name, and
// two with equal operands are still two.
pub use identity::{LlvmTypeId, LlvmTypeIdentity, SsaId, SsaIdentity};
