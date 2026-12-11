//! What a function may promise about the bounded integers that enter and leave
//! it: the gate on who can call it, and the door that stamps its result window.
//!
//! A window is a contract the compiler proves at every store into a slot, an
//! argument and a `return` included, so inside the program a bounded parameter
//! holds a value in its window and a bounded result lies in it. A promise stated
//! to LLVM outlives that proof's reach: a caller the proof never saw makes the
//! attribute a poison value. [`HirFunction::windows_are_kept`] is the one answer
//! to "can only callers the proof saw reach this function".
//!
//! Entry invariant: `reach` and `address_taken` are stamped. Exit invariant: none
//! (a pure read, and one write door).

use axle_hir_core::ty::SlotWindow;
use axle_hir_core::verdict::FunctionAddress;

use crate::program::model::function::HirFunction;

impl HirFunction {
    /// `true` when every caller of this function is a call this program checked
    /// against the declared windows, and every value it returns passed the check.
    ///
    /// Four ways to be out of reach of the proof: a body this program did not
    /// judge (native, carried, unreached); an `extern "C"` export, a native symbol
    /// or the program entry, which something outside the program calls
    /// ([`Self::reachable_only_by_direct_calls`]); a function whose address is
    /// taken, which a dispatch switch, a spawn thunk or the coroutine driver calls
    /// with arguments no argument coercion produced; and an `async` function,
    /// whose declared result is not what its body returns.
    ///
    /// The direction is the point: a `false` here costs an optimisation, a wrong
    /// `true` hands LLVM a range its caller can break.
    pub fn windows_are_kept(&self, address: FunctionAddress) -> bool {
        self.is_window_judged_body()
            && self.reachable_only_by_direct_calls(address)
            && !self.is_async
            && self.async_frame.is_none()
    }

    /// Stamp [`Self::result_window`] — the fact's one write door.
    /// `hir_analyses::window_claims` is the single pass that concludes it.
    pub fn set_result_window(&mut self, result_window: Option<SlotWindow>) {
        self.result_window = result_window;
    }
}

#[cfg(test)]
mod tests {
    use axle_common::abi::fn_name;
    use axle_hir_core::verdict::Reach;

    use super::*;

    /// A free function the program judged and only direct calls reach.
    fn kept() -> HirFunction {
        HirFunction {
            name: "work".into(),
            reach: Reach::Reached,
            ..Default::default()
        }
    }

    #[test]
    fn test_windows_are_kept_for_a_direct_free_function() {
        assert!(kept().windows_are_kept(FunctionAddress::NotTaken));
    }

    #[test]
    fn test_windows_are_not_kept_when_the_address_is_taken() {
        assert!(!kept().windows_are_kept(FunctionAddress::Taken));
    }

    #[test]
    fn test_windows_are_not_kept_for_an_export_a_native_or_the_entry() {
        let export = HirFunction {
            c_export: true,
            ..kept()
        };
        let native = HirFunction {
            is_native: true,
            ..kept()
        };
        let entry = HirFunction {
            name: fn_name::MAIN.to_string(),
            ..kept()
        };
        for f in [export, native, entry] {
            assert!(!f.windows_are_kept(FunctionAddress::NotTaken), "{}", f.name);
        }
    }

    #[test]
    fn test_windows_are_not_kept_for_an_async_or_an_unreached_function() {
        let coroutine = HirFunction {
            is_async: true,
            ..kept()
        };
        let unreached = HirFunction {
            reach: Reach::Unreached,
            ..kept()
        };
        assert!(!coroutine.windows_are_kept(FunctionAddress::NotTaken));
        assert!(!unreached.windows_are_kept(FunctionAddress::NotTaken));
    }

    #[test]
    fn test_windows_are_not_kept_for_a_carried_body() {
        let carried = HirFunction {
            carried_body: true,
            ..kept()
        };
        assert!(!carried.windows_are_kept(FunctionAddress::NotTaken));
    }
}
