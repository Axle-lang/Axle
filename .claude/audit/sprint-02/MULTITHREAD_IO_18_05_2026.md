# async / multithread / IO — design doc (CLOSED as a sprint-02 audit)

This is a **greenfield design plan** for the state-machine async model (executor,
scheduler, reactor, waker, timer, cancellation, async sync primitives) and the
non-blocking IO layer — multi-week work, no defect to "fix" here.

Status reconciled:

- Thread-based `spawn fn()` + `await fut` works in production today.
- B-2 (cross-thread refcount) was **verified sound** — `axle_runtime/src/refcount.rs`
  uses `AtomicU32` strong/weak with Arc-style ordering (and the increment is now
  `Relaxed`, matching `Arc::clone`).
- Everything else (`async fn` → state machine, executor/reactor/timer, generic
  `Channel<T>`, cancellation/timeout, `Runnable` callback ABI, the E0511..E0523
  sema guard-rails) is the later async phase.

Tracked in `.claude/roadmap/remaining.md` §3.5 (lambdas/Runnable enabler) and §15
(strategic chantiers). This file is the source for that phase but is closed as a
sprint-02 audit; do not duplicate its catalog elsewhere.
