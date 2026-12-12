//! [`MachineCache`], the per-owner memo of built target machines.
//!
//! Entry: a [`MachineKey`] and the constructor that derives a machine from it.
//! Exit: one shared construction per distinct key, so a harness driving many
//! same-config compiles pays the LLVM subtarget scrape once.

use std::rc::Rc;

use super::target::{Machine, MachineKey, TargetMachineError};

/// A per-owner memo of the machines already built, keyed by [`MachineKey`].
/// Constructing one re-scrapes LLVM's subtarget info (not free), so an owner
/// driving many same-config compiles (a test harness, a long-running LSP)
/// amortises the scrape here.
///
/// A linear-scan `Vec`, not a `HashMap`: the key carries `String`s, and an
/// owner's distinct-config count stays tiny — a handful ever flow through one
/// cache.
///
/// It holds [`Rc`]s because the LLVM handle is `!Clone`, so sharing one
/// construction hands out reference-counted clones and never the machine
/// itself — which also keeps the cache `!Send`, matching the machine's own
/// thread affinity.
#[derive(Default)]
pub struct MachineCache {
    entries: Vec<(MachineKey, Rc<Machine>)>,
}

impl MachineCache {
    /// An empty cache. `const` so an owner can hold it directly in a
    /// `thread_local! { … const { … } }` with no lazy initialiser.
    pub const fn new() -> Self {
        Self {
            entries: Vec::new(),
        }
    }

    /// Return the cached machine for `key`, or build it with `build`, store the
    /// [`Rc`], and hand back a clone. A later call with an equal `key` returns
    /// the very allocation the first built, so `build` runs at most once per
    /// distinct key.
    ///
    /// `build` receives the key and must derive the machine from it alone
    /// ([`build_machine_for_key`] is that constructor): a machine built from
    /// anything the key does not carry would be served to every later caller
    /// whose key happens to match.
    ///
    /// # Errors
    /// Propagates whatever `build` returns on a first miss; a cache hit never
    /// re-invokes `build`, so it never errors.
    pub fn get_or_try_build(
        &mut self,
        key: MachineKey,
        build: impl FnOnce(&MachineKey) -> Result<Machine, TargetMachineError>,
    ) -> Result<Rc<Machine>, TargetMachineError> {
        if let Some((_, machine)) = self.entries.iter().find(|(k, _)| k == &key) {
            return Ok(Rc::clone(machine));
        }
        let machine = Rc::new(build(&key)?);
        self.entries.push((key, Rc::clone(&machine)));
        Ok(machine)
    }
}
