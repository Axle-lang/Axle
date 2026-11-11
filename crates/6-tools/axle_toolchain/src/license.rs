//! The licence question, asked before anything is downloaded.
//!
//! The libraries are Microsoft's and are fetched under Microsoft's terms, so
//! the answer has to be the user's: it is read from the terminal, and anything
//! but a plain yes is a refusal. A script answers with `--accept-license`,
//! which is a decision somebody wrote down.

use std::io::{self, BufRead, Write};

use crate::fetch::InstallError;

/// Where Microsoft publishes the terms the download falls under.
pub(crate) const LICENSE_URL: &str = "https://go.microsoft.com/fwlink/?LinkId=2086102";

/// The one answer that accepts.
const ACCEPT: &str = "yes";

/// Show the terms' address and read the answer.
pub(crate) fn ask() -> Result<(), InstallError> {
    println!(
        "The Windows SDK and MSVC runtime libraries are Microsoft's, downloaded from \
         Microsoft's servers under the licence at:\n  {LICENSE_URL}"
    );
    print!("Do you accept it? (yes / no) ");
    io::stdout()
        .flush()
        .map_err(|e| InstallError::Terminal(e.to_string()))?;

    let mut answer = String::new();
    io::stdin()
        .lock()
        .read_line(&mut answer)
        .map_err(|e| InstallError::Terminal(e.to_string()))?;
    accepted(&answer)
}

/// `Ok` only for a plain yes: an empty line, a typo or an end of input is not
/// consent.
fn accepted(answer: &str) -> Result<(), InstallError> {
    match answer.trim().eq_ignore_ascii_case(ACCEPT) {
        true => Ok(()),
        false => Err(InstallError::LicenseDeclined),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_accepted_plain_yes_in_any_case_accepts() {
        assert!(accepted("yes\n").is_ok());
        assert!(accepted("  YES \r\n").is_ok());
    }

    /// Nothing short of the word is consent: not an empty line, not `y`, not
    /// the end of input a closed terminal gives.
    #[test]
    fn test_accepted_anything_else_declines() {
        for answer in ["", "\n", "y", "no", "yes please", "oui"] {
            assert!(
                matches!(accepted(answer), Err(InstallError::LicenseDeclined)),
                "`{answer}` must not accept"
            );
        }
    }
}
