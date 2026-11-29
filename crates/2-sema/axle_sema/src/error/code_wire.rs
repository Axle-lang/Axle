//! The stable wire spelling of [`ErrorCode`]: `E0xxx` text in and out.
//!
//! Split from [`super::code`], which holds the variants and their meaning, for
//! the question this file answers: how a code crosses the LSP boundary. One
//! variant list generates both directions, so the two cannot disagree, and
//! `stable_id`'s `match` is exhaustive, so a variant missing from the list is a
//! compile error.

use std::fmt;

use super::code::ErrorCode;

/// Defines both directions of the stable wire spelling from a single
/// variant list. `stable_id`'s `match` is exhaustive, so adding an
/// [`ErrorCode`] variant without listing it here is a compile error —
/// the spelling table can't silently fall out of sync with the enum.
macro_rules! error_code_wire {
    ($($code:ident),* $(,)?) => {
        impl ErrorCode {
            /// Stable wire spelling (`"E0001"`). Source of truth for
            /// encoding the code across the LSP boundary, decoupled from
            /// `Debug`/`Display` so a derive change can't shift it.
            pub fn stable_id(&self) -> &'static str {
                match self {
                    $(ErrorCode::$code => stringify!($code),)*
                }
            }

            /// Inverse of [`ErrorCode::stable_id`]: parse a wire spelling
            /// back into a code, or `None` if it names no known slot.
            pub fn from_stable_id(s: &str) -> Option<Self> {
                match s {
                    $(_ if s == stringify!($code) => Some(ErrorCode::$code),)*
                    _ => None,
                }
            }
        }
    };
}

error_code_wire!(
    E0001, E0002, E0003, E0004, E0005, E0006, E0008, E0009, E0010, E0011, E0012, E0013, E0014,
    E0015, E0016, E0017, E0018, E0019, E0021, E0022, E0026, E0027, E0028, E0029, E0030, E0031,
    E0032, E0033, E0034, E0036, E0037, E0038, E0039, E0040, E0041, E0281, E0283, E0292, E0293,
    E0294, E0501, E0502, E0504, E0505, E0506, E0509, E0510, E0511, E0512, E0513, E0514, E0517,
    E0518, E0521, E0601, E0602, E0603, E0604, E0605, E0606, E0608, E0609, E0610, E0700, E0701,
    E0705, E0707, E0708, E0709, E0710, E0711, E0712, E0713, E0714, E0715, E0716, E0717, E0718,
    E0719, E0720, E0721, E0722, E0723, E0724, E0725, E0726, E0727, E0728, E0729, E0730, E0731,
    E0733, E0734, E0735, E0736, E0737, E0738, E0739, E0740, E0741, E0742, E0743, E0744, E0745,
    E0747, E0748, E0749, E0750, E0751, E0752, E0753, E0754, E0755, E0756, E0757, E0758, E0759,
    E0760, E0761, E0762, E0763, E0764, E0765, E0766, E0767, E0769, E0770, E0772, E0773, E0774,
    E0775, E0776, E0777, E0778, E0779, E0780, E0781, E0782, E0783, E0784, E0785, E0786, E0787,
    E0788, E0789, E0790, E0791, E0792, E0793, E0794, E0795, E0796, E0797, E0798, E0799, E0800,
    E0801, E0802, E0803, E0804, E0805, E0806, E0807, E0808, E0809, E0810, E0811, E0815, E0816,
    E0817, E0818, E0819, E0820, E0821, E0822,
);

impl fmt::Display for ErrorCode {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "{}", self.stable_id())
    }
}
