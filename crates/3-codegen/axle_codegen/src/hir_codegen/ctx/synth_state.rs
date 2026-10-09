//! Emission of a compiler-invented function under a per-function state of its
//! own.
//!
//! Entry: the builder sits inside some frame's body, with that frame's
//! [`super::emit_state::EmitState`] installed on the `ProgramCodegen`. Exit: the
//! frame's state is back, whether the closure succeeded or failed.

use std::mem;

use super::ProgramCodegen;
use crate::error::CodegenError;

impl<'ctx, 'hir> ProgramCodegen<'ctx, 'hir> {
    /// Run `emit` — which opens a `SynthFn` and fills it — with an empty
    /// `EmitState`, then give the surrounding frame its own back.
    ///
    /// The frame's arena cursor slot, load caches, entry block and lifetime slots
    /// name values of another function: a runtime call or an entry slot emitted
    /// against them would reference an instruction from inside a function that
    /// does not own it. The restore comes before the error propagates, so a
    /// failed synthesis leaves the caller's frame as it found it.
    pub(in crate::hir_codegen) fn emit_under_fresh_state<T>(
        &mut self,
        emit: impl FnOnce(&mut Self) -> Result<T, CodegenError>,
    ) -> Result<T, CodegenError> {
        let surrounding_frame = mem::take(&mut self.state);
        let emitted = emit(self);
        self.state = surrounding_frame;
        emitted
    }
}
