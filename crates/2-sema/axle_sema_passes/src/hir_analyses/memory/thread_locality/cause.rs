//! Why a class is in the escaping set: the first seed that put it there.
//!
//! The verdict itself is a membership test, and a membership test cannot say
//! which `spawn`, which extern signature or which field edge made a class
//! atomic. The cause is recorded beside the set while it is built and rendered
//! into a journal line by [`EscapeCause::describe`]; nothing that decides reads
//! it, so keeping it cannot change a stamp.
//!
//! Entry: a cause is filed the first time a class enters the escaping set.
//! Exit: every class of the set has exactly one cause, the earliest.

use axle_hir_core::ids::{FunctionId, TypeId};
use axle_hir_core::verdict::SpawnRuntime;

use axle_hir::program::HirProgram;

use crate::hir_analyses::thread_locality::type_fields;

/// The first reason a class could reach another thread.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum EscapeCause {
    /// The class is nested in the type of an argument of a launch in `function`.
    LaunchArgument {
        function: FunctionId,
        launch: SpawnRuntime,
    },
    /// The class is in the signature, or is the receiver class, of `callee`: the
    /// body a launch in `function` runs on the other thread.
    LaunchedSignature {
        function: FunctionId,
        launch: SpawnRuntime,
        callee: FunctionId,
    },
    /// The class is in the signature of a body-less `extern "C"` function, whose
    /// runtime side may hand the value to a thread this program cannot see.
    NativeSignature { function: FunctionId },
    /// The `field`th field of `owner` holds the class through a `Shared` / `Weak`
    /// layer, and `owner` is reachable from a class that crosses a thread.
    SharedField { owner: TypeId, field: usize },
    /// A value declared as `declared` crosses a thread, and the class may be
    /// what that value really is: an implementer of the trait, or a subclass.
    InstanceOf { declared: TypeId },
}

impl EscapeCause {
    /// The sentence a journal line carries for `class`'s cause.
    pub(super) fn describe(&self, program: &HirProgram, class: TypeId) -> String {
        let class = program.type_def(class).name();
        let function_name = |id: FunctionId| {
            program
                .try_function(id)
                .map_or_else(|| format!("function {}", id.0), |f| f.name.clone())
        };
        match self {
            EscapeCause::LaunchArgument { function, launch } => format!(
                "`{class}` is nested in an argument of a `{}` launch in `{}`, so an instance can reach another thread",
                launch.verb(),
                function_name(*function),
            ),
            EscapeCause::LaunchedSignature {
                function,
                launch,
                callee,
            } => format!(
                "`{class}` is in the signature of `{}`, which a `{}` launch in `{}` runs on another thread",
                function_name(*callee),
                launch.verb(),
                function_name(*function),
            ),
            EscapeCause::NativeSignature { function } => format!(
                "`{class}` is in the signature of the extern function `{}`, which may hand it to a thread this program cannot see",
                function_name(*function),
            ),
            EscapeCause::InstanceOf { declared } => format!(
                "a value declared as `{}` crosses a thread, and it may be an instance of `{class}`",
                program.type_def(*declared).name(),
            ),
            EscapeCause::SharedField { owner, field } => {
                let owner_def = program.type_def(*owner);
                let field_name = type_fields(owner_def)
                    .get(*field)
                    .map_or("<field>", |f| f.name);
                format!(
                    "`{}.{field_name}` holds `{class}` through a shared or weak handle, and `{}` is reachable from a class that crosses a thread",
                    owner_def.name(),
                    owner_def.name(),
                )
            }
        }
    }
}
