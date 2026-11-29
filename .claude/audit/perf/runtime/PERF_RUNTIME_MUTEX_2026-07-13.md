# Perf runtime — Mutex (uncontended fast path, futex, spin)

> Last review: 2026-11-29

**Date:** 2026-07-13
**Lens:** perf — mechanics of the lock primitive: uncontended fast path, adaptive spin / futex, count of atomics per critical section

> **Status (checked on 2026-11-29): the implementation named below has moved.** `crates/4-runtime/axle_runtime/src/concurrency/mutex.rs` no longer exists. The runtime `synchronized` lives in `crates/4-runtime/axle_runtime/src/concurrency/synchronized.rs` with its entries in `synchronized/entries.rs` (`axle_mutex_lock`, `axle_mutex_unlock`) and its registry in `synchronized/registry.rs` (`MUTEX_SHARD_COUNT`, `Registry`). Re-entrance is decided by `TaskLock` in `concurrency/wait/lock.rs`, which sits on the `RawMutex` of `concurrency/sync/platform/unix.rs` (see `concurrency/sync/primitives/mutex.rs`). The names `shard_index`, `owner_tid` and `reentries` no longer exist; the shard index is `crate::shard::index`. The findings below are re-read against this tree; the atomic counts are not re-measured.

Angle **primitive**, distinct from `sprint-11/PERF_RUNTIME_CONCURRENCY_IO`, which dealt with the *registry* mechanics of the mutex (P1-c: the global `Mutex<HashMap>` serialises every key; P2-c: unguarded `LOCKS`/`UNLOCKS` counters; P2-d: absence of a single-thread short-circuit). Those three findings remain valid and **are not repeated here** — they are referenced. The new lens: **how many atomic operations** an uncontended `synchronized` costs, what the `parking_lot::RawMutex` already provides (adaptive spin + futex, to be protected), and why the **re-entrant path** — supposed to be almost free — still pays a round trip on the global lock. Read-only; figures `(à confirmer)`. File (at the time of the sheet): `crates/4-runtime/axle_runtime/src/concurrency/mutex.rs`.

---

## Summary

The real blocking primitive — the custom `RawMutex` of `concurrency/sync/platform/unix.rs` (a state word, a bounded spin, then a futex park; `WaitOnAddress` on Windows) — is **excellent**, and is reached only on real contention. It is the right base, not to be regressed. (The 2026-07-13 sheet called it `parking_lot::RawMutex`; the runtime no longer depends on `parking_lot`.) The registry above it is **sharded** — 16 independent shards (`MUTEX_SHARD_COUNT`, `registry.rs:41`; `Registry` `registry.rs:82-85`; index via `crate::shard::index` in `Registry::shard_of`, `registry.rs:88-108`) — so two distinct keys no longer serialise. What remains is the **order of operations**: each `synchronized`, even uncontended and even **re-entrant**, first goes through its shard (`shard_of(key).lock()` + HashMap entry + `refs` count) *before* `TaskLock::try_lock` decides re-entrance. The re-entrant path (recursion under `synchronized`) therefore still pays the shard round trip that a thread-local counter would avoid. The atomic count of the 2026-07-13 sheet no longer describes the code (see S3).

| Severity | Subject |
|---|---|
| S2 | Re-entrant path: a re-entrant `synchronized` pays `shard_of(key).lock()` + lookup **before** `try_lock` sees that it is re-entrant → shared lock for a thread-local operation |
| S3 | Uncontended fast path: a shard round trip plus the lock-state step, where a bare futex needs one CAS (atomic count not re-measured) |
| S4 | `current_tid()`: TLS access (`TID.with`) on the lock state path; recomputed instead of cached |
| — | `RawMutex` (spin+futex) already optimal and registry already sharded — **to be protected** |

---

## Findings

### [S2] — synchronized/entries.rs (`axle_mutex_lock`) — the re-entrant path pays the shard lock

**Problem.** `axle_mutex_lock` *always* takes the key's shard lock first: `KEYS.shard_of(key).lock()` (the first statement of the body, `entries.rs`), `map.entry(key).or_insert_with(…)` (hash + probe), `entry.refs` saturating increment, then `entry.state.try_lock()`. Only that call decides re-entrance: `LockState::take` (`wait/lock.rs`) matches `owner == me` and bumps `depth`. The `Arc::clone` of the 2026-07-13 code is gone from this path; the clone is taken only when the lock is contended. In other words, a **re-entrant** acquisition — the same thread re-locking a key it already holds, the case of a recursive function or of two nested `synchronized` methods on the same monitor — crosses the whole registry only to reach a depth increment that needs no shared state.

**Why it costs.** Re-entrance is the case the design promises to be free (“a thread that already owns a lock can re-enter it without blocking”, `synchronized.rs` module doc). It is not free: it pays a `keys(key).lock()`, a HashMap hash + probe, and an `Arc::clone`/drop (2 atomics). The 16-way sharding (`synchronized/registry.rs:41`) bounds the *contention* — threads locking other keys mostly fall on other shards — but removes **none** of these operations from the re-entrant path. On code that recurses under `synchronized` (a synchronised tree walk, a re-entrant callback under a monitor), each recursion level repeats this round trip, turning an operation that should be a local counter increment into a shared lock acquisition.

**Correction.** The clean fix remains to **store the lock word in the object** (an embedded lock state pointed to by `lock_ptr`), a decision to stamp on the sema/codegen side — the runtime would then read `owner_tid` / `reentries` directly from the object, with no registry and no `Arc`. The re-entrant path would become a `fetch_add` on a field of the object, with zero shared lock. Short of this deeper change: keep a **thread-local cache of the last monitor held** (`(key, Arc<PerKey>)`), letting the re-entrant path short-circuit the registry when `key` matches the cache and `owner_tid == tid` — a re-entrant hit then pays zero shared lock. No such cache exists today. Semantics preserved (same re-entrance counters, same eviction at the last unlock). `(à confirmer)`.

**Ref.** `synchronized/entries.rs` (`axle_mutex_lock`, shard lock then `try_lock`), `wait/lock.rs` (`LockState::take`, the re-entrance test **after** the registry), `synchronized/registry.rs:41,82-108` (the sharding, which bounds contention without shortening the path).

---

### [S3] — synchronized/entries.rs (`axle_mutex_lock`) — the uncontended fast path crosses the registry

**Problem.** An uncontended, non-re-entrant `synchronized` takes the shard lock (one uncontended acquisition), bumps `refs` under it, then calls `try_lock` on the key's `TaskLock`, which takes the lock state (`wait/lock.rs`). An ideal uncontended lock (a bare futex, like an uncontended `std::sync::Mutex`) costs **1** CAS on acquisition. The 2026-07-13 count of "about 5–6 atomic operations" named `owner_tid` and `reentries` atomics that no longer exist; the current count was not measured.

**Why it costs.** The registry indexed by address forces this stacking: because the state lives in a shared `HashMap` and not in the object, each entry and exit must find it (lock + lookup) and maintain its liveness (`refs`, plus the `Arc` on the contended path). The owner and depth fields of `LockState` add re-entrance on top of the `RawMutex`. Across threads, the shard lock and the `refs` counter it guards touch shared cache lines, which costs coherence traffic beyond the instruction count alone.

**Why this is S3 and not S2.** The `RawMutex` base **is** optimal (adaptive spin + futex) and is reached only on real contention — the stacking of atomics is the price of re-entrance plus the registry, two real features. Reducing it requires the deeper change (the word in the object, S2 above). Nothing new to do here beyond that lever; noted to quantify the gap with the bare futex.

**Correction.** Covered by S2 (state in the object → 1 atomic). Do not touch the `RawMutex`. The unlock no longer takes the shard lock twice: the release and the `refs` decrement share one section of `axle_mutex_unlock`, and the waiter is woken after the shard lock is dropped. An evicted free lock is recycled into the shard's spares (`registry.rs`, `Shard::recycle`), so an uncontended entry allocates nothing. `(à confirmer)`.

**Ref.** `synchronized/entries.rs` (`axle_mutex_lock`, `axle_mutex_unlock`), `wait/lock.rs` (`LockState`, `take`), `synchronized/registry.rs` (`Shard::recycle`), `sync/platform/unix.rs` (`RawMutex`, the base to protect).

---

### [S4] — sync/platform/thread_id.rs (`current_tid`) — the thread id recomputed on the lock state path

**Problem.** `current_tid()` (`sync/platform/thread_id.rs:33`) reads a `thread_local! TID` via `TID.with(|v| *v)`, called from `LockState` in `wait/lock.rs` (`take`, `owner_runs_elsewhere`). Each call is a TLS access (resolution of the thread-local block + read).

**Why it is only S4.** A TLS access is cheap (often a single `mov` from `fs`/`gs` on x86) and `TID` is already cached after the first lazy init. Noted only because it adds to the stacking on the fast path (S3): on a path aiming at the minimum number of operations, a thread id could be passed or cached rather than re-resolved at each end. Marginal.

**Correction.** None in isolation. If the thread-local cache of the last monitor (S2) is introduced, the id can be stored there and read with the state, saving the separate TLS resolution. `(marginal)`.

**Ref.** `sync/platform/thread_id.rs:33-47` (`current_tid`), `wait/lock.rs` (`LockState::take`, `owner_runs_elsewhere`).

---

## Synthesis

| Severity | Count | Items |
|---|---|---|
| S2 | 1 | The re-entrant path pays the shard lock (`synchronized/entries.rs`, `axle_mutex_lock`) |
| S3 | 1 | The uncontended fast path crosses the registry vs 1 CAS for a bare futex (`synchronized/entries.rs`) |
| S4 | 1 | `current_tid()` re-resolved on the lock state path (`sync/platform/thread_id.rs`, `wait/lock.rs`) |

**Verdict.** The **blocking primitive is already ideal**: the platform `RawMutex` embeds the spin and the futex park, and is touched only on real contention — exactly what an uncontended fast path needs underneath, **to be protected**. The registry above it has been sharded, which removes the serialisation between keys. The remaining overhead is the **path**: because the lock state lives in a `HashMap` indexed by address (and not in the object), each `synchronized` — re-entrant included — pays a lock + lookup + `Arc` round trip before even seeing whether there is contention, and sharding does not shorten this path, it only reduces its contention. The lever that counts is **not** a local runtime patch: **storing the lock word in the object**, a fact to stamp on the sema/codegen side, brings the fast path and re-entrance to 1 atomic. In the meantime, a thread-local cache of the last monitor held would cut the re-entrant path from the registry without changing the semantics.

**A single-thread short-circuit is rejected, not forgotten.** A guard `!threads_spawned()` on the locking path was implemented and then removed: a `spawn` inside a block already held flips the process-wide flag **in the middle of the critical section**, and the updates get lost. The flag still exists (`crate::spawn_latch::threads_spawned`, set by `coro/offload/pool.rs`, `carrier/registry.rs` and `thread/os_pair.rs`) and is read by `ffi/process_env`, the stdlib's `native/handles.rs` and `native/sys/process.rs`; no occurrence in the lock path. Re-establishing the same form would reopen the same hole — it would take a contention tracking **per lock**, not a global flag. **Nothing to correct in the runtime alone without the sema lever; do not regress `RawMutex`.**

## Limits / Uncabled

| Item | State | Where it would plug in | Ledger |
|---|---|---|---|
| Re-entrant `synchronized` pays the registry round trip (S2); lock word in the object (the sema-stamped lever) | Not started (re-read 2026-11-29; see the status note) | `concurrency/synchronized/entries.rs` and `concurrency/wait/lock.rs`; a stamped lock-word fact on the HIR | §956 |
| `current_tid()` re-resolved on the lock state path (S4) | Not started | the same primitive, once the state is in the object | §956 |
