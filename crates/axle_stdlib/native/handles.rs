//! Process-wide handle registry for opaque class instances.
//!
//! Audit `AXLE_STDLIB_REFONTE.md` §4.5 — Axle's side represents
//! stdlib class instances (`File`, `BufferedReader`, …) as `i32`
//! handles because the user code never touches the real Rust
//! types. The Rust side owns `Arc<T>` (often `Arc<Mutex<T>>`) that
//! live forever-ish — the handle is the only way to get at them.
//!
//! Design:
//!
//! - One global `RwLock<HashMap<i32, Arc<dyn Any + Send + Sync>>>`
//!   backed by `OnceLock`.
//! - IDs are monotonically increasing `i32` starting at 1. `0` is
//!   reserved as "invalid handle" so zero-initialised memory
//!   doesn't accidentally point to a real resource.
//! - `register<T>(value)` boxes the value in `Arc::new(value)`,
//!   inserts into the map, returns the fresh id.
//! - `with<T, R>(id, f)` looks up the id, downcasts to `Arc<T>`,
//!   and runs `f` on the borrow. Returns `Some(R)` on hit, `None`
//!   on miss. No mutable access — methods that mutate go through
//!   `Mutex<_>` inside the stored value (matching the existing
//!   `native/io.rs` conventions).
//! - `release(id)` drops the handle; safe to call on a missing id.

use std::any::Any;
use std::collections::HashMap;
use std::sync::atomic::{AtomicI32, Ordering};
use std::sync::{Arc, OnceLock, RwLock};

type Registry = RwLock<HashMap<i32, Arc<dyn Any + Send + Sync>>>;

fn registry() -> &'static Registry {
    static CELL: OnceLock<Registry> = OnceLock::new();
    CELL.get_or_init(|| RwLock::new(HashMap::new()))
}

fn next_id() -> i32 {
    static NEXT: AtomicI32 = AtomicI32::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

/// Register `value`, return a fresh handle id (> 0).
pub fn register<T: Any + Send + Sync + 'static>(value: T) -> i32 {
    let id = next_id();
    let boxed: Arc<dyn Any + Send + Sync> = Arc::new(value);
    registry()
        .write()
        .expect("stdlib handle registry poisoned")
        .insert(id, boxed);
    id
}

/// Run `f` with a reference to the `T` stored under `id`. Returns
/// `None` if the id is unknown or the stored type doesn't match.
pub fn with<T: Any + Send + Sync + 'static, R>(id: i32, f: impl FnOnce(&T) -> R) -> Option<R> {
    if id == 0 {
        return None;
    }
    let guard = registry().read().ok()?;
    let any = guard.get(&id)?.clone();
    drop(guard);
    let typed: Arc<T> = any.downcast::<T>().ok()?;
    Some(f(&typed))
}

/// Drop the handle associated with `id`. No-op if the id is unknown.
pub fn release(id: i32) {
    if id == 0 {
        return;
    }
    if let Ok(mut guard) = registry().write() {
        guard.remove(&id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn register_and_read_back_a_string() {
        let id = register("hello".to_string());
        assert!(id > 0);
        let got = with::<String, usize>(id, |s| s.len()).expect("hit");
        assert_eq!(got, 5);
        release(id);
        assert!(with::<String, _>(id, |s| s.len()).is_none());
    }

    #[test]
    fn wrong_type_returns_none() {
        let id = register(42_u64);
        assert!(with::<String, usize>(id, |_| 0).is_none());
        release(id);
    }

    #[test]
    fn invalid_handle_returns_none() {
        assert!(with::<String, _>(0, |_| ()).is_none());
        assert!(with::<String, _>(99_999, |_| ()).is_none());
        release(0);
        release(99_999);
    }

    #[test]
    fn ids_are_unique_and_monotonic() {
        let a = register(1_u8);
        let b = register(2_u8);
        assert!(b > a);
        release(a);
        release(b);
    }
}
