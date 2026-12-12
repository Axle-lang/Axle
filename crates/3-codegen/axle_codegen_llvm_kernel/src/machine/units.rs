//! Concurrent per-unit emission — the thread and `Context` mechanism behind
//! building one program as several object files.
//!
//! LLVM's `Context` owns every type and value derived from it and is not
//! `Send`, so a `Module` cannot be built on one thread and used on another.
//! [`emit_units`] gives each worker its own `Context` and lets nothing
//! LLVM-owned cross a thread boundary: the caller's closure builds, optimises
//! and writes its module inside one worker, and only its return value comes
//! back.
//!
//! Mechanism only — what a unit *is*, and which functions it holds, is the
//! back-end's decision.

use std::path::{Path, PathBuf};
use std::thread;

use crate::ir::context::Context;

/// Why one unit did not produce its object file.
///
/// [`Self::Panicked`] is separate because a worker that unwound carries no
/// error of the caller's: the fact that a unit is missing is all there is, and
/// a build that linked one object fewer would fail on an undefined symbol whose
/// cause is a thread that is gone.
#[derive(Debug)]
pub enum UnitEmitError<E> {
    /// The caller's closure returned an error for the unit at this index.
    Unit(E),
    /// The worker for the unit at this index unwound. `detail` is the panic's
    /// message when it carried one: a compiler assertion names its invariant
    /// there, and a diagnostic that dropped it would name a unit and nothing
    /// else.
    Panicked {
        /// Which unit's worker unwound.
        index: usize,
        /// The `&str` / `String` payload of the panic, when it had one.
        detail: Option<String>,
    },
}

/// Run one worker per entry of `outputs`, each with its own `Context`, and
/// collect what they returned **in unit order**.
///
/// `emit` is handed its worker's context, its unit index and the path its
/// object file must land at. It owns everything between: building the module,
/// optimising it, writing it.
///
/// Every unit's error is collected rather than raced — reporting whichever
/// thread failed first would make the diagnostic depend on the scheduler.
pub fn emit_units<T, E>(
    outputs: &[PathBuf],
    emit: impl Fn(&Context, usize, &Path) -> Result<T, E> + Sync,
) -> Result<Vec<T>, Vec<UnitEmitError<E>>>
where
    T: Send,
    E: Send,
{
    let mut results: Vec<Result<T, UnitEmitError<E>>> = Vec::with_capacity(outputs.len());
    thread::scope(|scope| {
        let handles: Vec<_> = outputs
            .iter()
            .enumerate()
            .map(|(index, output)| {
                let emit = &emit;
                scope.spawn(move || {
                    let context = Context::new();
                    emit(&context, index, output)
                })
            })
            .collect();
        for (index, handle) in handles.into_iter().enumerate() {
            results.push(match handle.join() {
                Ok(Ok(value)) => Ok(value),
                Ok(Err(e)) => Err(UnitEmitError::Unit(e)),
                Err(payload) => Err(UnitEmitError::Panicked {
                    index,
                    detail: payload
                        .downcast_ref::<&str>()
                        .map(|s| (*s).to_string())
                        .or_else(|| payload.downcast_ref::<String>().cloned()),
                }),
            });
        }
    });

    let mut values = Vec::with_capacity(results.len());
    let mut errors = Vec::new();
    for result in results {
        match result {
            Ok(value) => values.push(value),
            Err(e) => errors.push(e),
        }
    }
    if errors.is_empty() {
        Ok(values)
    } else {
        Err(errors)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;
    use std::{panic, ptr};

    use super::*;

    /// An empty partition is nothing to build: the call answers an empty list and no
    /// worker is started for a module that would be thrown away.
    #[test]
    fn test_emit_units_with_no_outputs_answers_empty_and_runs_no_worker() {
        let runs = AtomicUsize::new(0);
        let outputs: Vec<PathBuf> = Vec::new();

        let got = emit_units(&outputs, |_ctx, _index, _path| {
            runs.fetch_add(1, Ordering::SeqCst);
            Ok::<_, ()>(())
        })
        .expect("an empty partition is not a failure");

        assert!(got.is_empty(), "no unit means no result");
        assert_eq!(
            runs.load(Ordering::SeqCst),
            0,
            "no worker may run for an empty partition"
        );
    }

    /// A worker that panics with a literal message reports that message as its
    /// detail, since a compiler assertion names its invariant there.
    #[test]
    fn test_emit_units_reports_a_literal_panic_message_as_detail() {
        let outputs: Vec<PathBuf> = (0..3).map(|i| PathBuf::from(format!("u{i}.o"))).collect();
        let hook = panic::take_hook();
        panic::set_hook(Box::new(|_| {}));
        let err = emit_units(&outputs, |_ctx, index, _path| {
            if index == 1 {
                panic!("unit one gave up");
            }
            Ok::<_, ()>(index)
        })
        .expect_err("the panicking unit must surface");
        panic::set_hook(hook);

        assert!(
            matches!(
                err.as_slice(),
                [UnitEmitError::Panicked { index: 1, detail: Some(d) }] if d.as_str() == "unit one gave up"
            ),
            "the literal panic message must travel with the index, got {err:?}"
        );
    }

    /// A payload that is not text has no message to carry, so the detail is absent
    /// rather than invented.
    #[test]
    fn test_emit_units_reports_a_non_text_panic_payload_with_no_detail() {
        const PANIC_CODE: u32 = 7;
        let outputs: Vec<PathBuf> = (0..2).map(|i| PathBuf::from(format!("u{i}.o"))).collect();
        let hook = panic::take_hook();
        panic::set_hook(Box::new(|_| {}));
        let err = emit_units(&outputs, |_ctx, index, _path| {
            if index == 0 {
                panic::panic_any(PANIC_CODE);
            }
            Ok::<_, ()>(index)
        })
        .expect_err("the panicking unit must surface");
        panic::set_hook(hook);

        assert!(
            matches!(
                err.as_slice(),
                [UnitEmitError::Panicked {
                    index: 0,
                    detail: None
                }]
            ),
            "a non-text payload must surface with no detail, got {err:?}"
        );
    }

    /// Every failing unit's error is listed in unit order, so the diagnostic does not
    /// depend on which thread happened to finish first.
    #[test]
    fn test_emit_units_lists_failing_units_in_unit_order() {
        let outputs: Vec<PathBuf> = (0..5).map(|i| PathBuf::from(format!("u{i}.o"))).collect();

        let err = emit_units(&outputs, |_ctx, index, _path| {
            if index == 1 || index == 3 {
                Err(index)
            } else {
                Ok(index)
            }
        })
        .expect_err("two units fail");

        assert!(
            matches!(
                err.as_slice(),
                [UnitEmitError::Unit(1), UnitEmitError::Unit(3)]
            ),
            "the errors must follow unit order, got {err:?}"
        );
    }

    /// A refused unit and an unwound unit are both missing outputs, so both are listed:
    /// dropping the panic would leave a build that is short one object and says nothing.
    #[test]
    fn test_emit_units_keeps_a_failure_and_a_panic_both_in_the_error_list() {
        let outputs: Vec<PathBuf> = (0..3).map(|i| PathBuf::from(format!("u{i}.o"))).collect();
        let hook = panic::take_hook();
        panic::set_hook(Box::new(|_| {}));
        let err = emit_units(&outputs, |_ctx, index, _path| {
            if index == 1 {
                panic!("unit one gave up");
            }
            if index == 0 {
                return Err(index);
            }
            Ok::<_, usize>(index)
        })
        .expect_err("two units are missing");
        panic::set_hook(hook);

        assert!(
            matches!(
                err.as_slice(),
                [
                    UnitEmitError::Unit(0),
                    UnitEmitError::Panicked { index: 1, .. }
                ]
            ),
            "both missing units must be reported, got {err:?}"
        );
    }

    /// Results come back in unit order whatever order the workers finish in —
    /// the link line is a function of the partition, not of the scheduler.
    #[test]
    fn test_emit_units_returns_results_in_unit_order() {
        let outputs: Vec<PathBuf> = (0..8).map(|i| PathBuf::from(format!("u{i}.o"))).collect();
        let got = emit_units(&outputs, |_ctx, index, path| {
            // The later units sleep longer, so completion order is the reverse
            // of unit order and an unordered collect would be visible.
            thread::sleep(Duration::from_millis((8 - index as u64) * 2));
            Ok::<_, ()>((index, path.to_path_buf()))
        })
        .expect("no unit fails");
        let indices: Vec<usize> = got.iter().map(|(i, _)| *i).collect();
        assert_eq!(indices, (0..8).collect::<Vec<_>>());
        assert_eq!(got[3].1, outputs[3]);
    }

    /// Each worker gets its own `Context`: two units must never be handed the
    /// same one, since a `Module` from one cannot be used with the other.
    #[test]
    fn test_emit_units_gives_each_worker_its_own_context() {
        let outputs: Vec<PathBuf> = (0..4).map(|i| PathBuf::from(format!("u{i}.o"))).collect();
        let addresses = emit_units(&outputs, |ctx, _index, _path| {
            Ok::<_, ()>(ptr::from_ref(ctx) as usize)
        })
        .expect("no unit fails");
        let mut unique = addresses.clone();
        unique.sort_unstable();
        unique.dedup();
        assert_eq!(unique.len(), addresses.len(), "contexts must not be shared");
    }

    /// Every failing unit's error is reported, not just the first to finish.
    #[test]
    fn test_emit_units_collects_every_unit_error() {
        let outputs: Vec<PathBuf> = (0..5).map(|i| PathBuf::from(format!("u{i}.o"))).collect();
        let err = emit_units(&outputs, |_ctx, index, _path| {
            if index % 2 == 0 {
                Err(index)
            } else {
                Ok(index)
            }
        })
        .expect_err("three units fail");
        assert_eq!(err.len(), 3);
        assert!(err
            .iter()
            .all(|e| matches!(e, UnitEmitError::Unit(i) if i % 2 == 0)));
    }

    /// A worker that unwinds is reported as a missing unit at its index, not
    /// silently dropped — a build one object short fails at the linker with a
    /// symbol that explains nothing.
    #[test]
    fn test_emit_units_reports_a_panicking_worker_by_index() {
        let outputs: Vec<PathBuf> = (0..3).map(|i| PathBuf::from(format!("u{i}.o"))).collect();
        let hook = panic::take_hook();
        panic::set_hook(Box::new(|_| {}));
        let err = emit_units(&outputs, |_ctx, index, _path| {
            assert_ne!(index, 1, "unit 1 unwinds on purpose");
            Ok::<_, ()>(index)
        })
        .expect_err("the panicking unit must surface");
        panic::set_hook(hook);
        // The payload travels with the index: an `assert_ne!` names what it
        // compared, and that text is what the diagnostic will carry.
        assert!(matches!(
            err.as_slice(),
            [UnitEmitError::Panicked { index: 1, detail: Some(d) }] if d.contains("unit 1 unwinds on purpose")
        ));
    }
}
