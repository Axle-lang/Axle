//! The free functions the compiler answers itself: reserved names with no
//! declaration behind them, read by sema's dispatch and by the editor.

/// `getUnchecked(arr, i)`: an element read without its bounds check.
pub const GET_UNCHECKED: &str = "getUnchecked";

/// `setUnchecked(arr, i, value)`: an element write without its bounds check.
pub const SET_UNCHECKED: &str = "setUnchecked";

/// `narrowChecked<T>(x)`: a narrowing that stops the program when `x` does not
/// fit.
pub const NARROW_CHECKED: &str = "narrowChecked";
