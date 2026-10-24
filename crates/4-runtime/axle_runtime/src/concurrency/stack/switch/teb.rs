//! Byte offsets, in the 64-bit Windows `_TEB`, of the words the switch moves.
//!
//! The layout is the one `ntpebteb.h` publishes for x86-64, and AArch64 Windows
//! shares it for every field named here. The assembly of both Windows arms and
//! the probes in the tests read these constants, so an offset is spelled once.
//!
//! The `_TEB` is the OS's, so no assert here can pin an offset to the type.
//! The `NT_TIB` pair is the documented prefix of the structure.
//! `ActivationContextStackPointer` is pinned by a Windows test that activates a
//! real activation context and checks that the word at this offset points at
//! the structure whose `ActiveFrame` the activation changes. The other offsets
//! are exercised by the Windows switch test that moves the TIB with the stack
//! pointer and reads the same words back.

/// `NT_TIB.StackBase`: the high address of the stack the thread runs on.
pub(crate) const TEB_STACK_BASE_OFFSET: usize = 0x08;

/// `NT_TIB.StackLimit`: the low address the stack may be pushed to before the
/// memory manager commits another page.
pub(crate) const TEB_STACK_LIMIT_OFFSET: usize = 0x10;

/// `ActivationContextStackPointer`: a pointer to the thread's
/// `ACTIVATION_CONTEXT_STACK`, which is allocated apart from the TEB.
pub(crate) const TEB_ACTIVATION_CONTEXT_STACK_OFFSET: usize = 0x2C8;

/// `DeallocationStack`: the low end of the reservation the stack lives in.
pub(crate) const TEB_DEALLOCATION_STACK_OFFSET: usize = 0x1478;
