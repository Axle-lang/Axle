//! How far a function is on its way to being a state machine.

use crate::ids::TypeId;

/// Whether a body is compiled as a state machine, and whether it has been
/// rewritten into one yet.
///
/// One value rather than a flag beside an optional frame: a frame on a function
/// that is no machine cannot be written down.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub enum MachineForm {
    /// An ordinary function, which runs on its caller's stack.
    #[default]
    Plain,
    /// A machine whose body still reads as the source wrote it.
    Unlowered,
    /// The resume function of a machine: its one parameter is the heap frame,
    /// and its LLVM signature is `i64 (ptr)`.
    Resume {
        /// The class of that frame.
        frame: TypeId,
    },
}

impl MachineForm {
    /// `true` for a machine, lowered or not.
    pub fn is_machine(self) -> bool {
        match self {
            MachineForm::Plain => false,
            MachineForm::Unlowered | MachineForm::Resume { .. } => true,
        }
    }

    /// The class of the frame, once the body is a resume function.
    pub fn frame(self) -> Option<TypeId> {
        match self {
            MachineForm::Plain | MachineForm::Unlowered => None,
            MachineForm::Resume { frame } => Some(frame),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FRAME: TypeId = TypeId::new(7);

    #[test]
    fn test_machine_form_default_is_an_ordinary_function() {
        assert_eq!(MachineForm::default(), MachineForm::Plain);
        assert!(!MachineForm::Plain.is_machine());
        assert_eq!(MachineForm::Plain.frame(), None);
    }

    #[test]
    fn test_machine_form_unlowered_is_a_machine_without_a_frame() {
        assert!(MachineForm::Unlowered.is_machine());
        assert_eq!(MachineForm::Unlowered.frame(), None);
    }

    #[test]
    fn test_machine_form_resume_is_a_machine_with_its_frame() {
        let resume = MachineForm::Resume { frame: FRAME };
        assert!(resume.is_machine());
        assert_eq!(resume.frame(), Some(FRAME));
    }
}
