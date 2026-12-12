//! An `async fn` rewritten into a coroutine state machine — its frame, its
//! segments, and the `await` points split out.

pub mod async_lowering;
