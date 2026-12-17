// The CPU features LLVM knows for a target machine, behind a C signature.
//
// LLVM's C API lists no features, and an unknown one in a feature string is
// answered with a warning on stderr that no caller can catch. The table the
// target's own backend was built from is C++ (`MCSubtargetInfo`), so this file
// turns it into one callback per entry and is the only place that knows it was
// ever C++.
//
// The names come from the LLVM the compiler links, so a feature the backend
// gains is a feature the compiler accepts with no table of ours to update.

#include <string>

#include "llvm-c/TargetMachine.h"
#include "llvm/ADT/StringRef.h"
#include "llvm/MC/MCSubtargetInfo.h"
#include "llvm/Target/TargetMachine.h"

extern "C" {

/// Receives one feature: its name and LLVM's one-line description of it.
typedef void (*axle_feature_sink)(void *context, const char *name, const char *description);

/// Hand every feature the machine's backend defines to `sink`, in the order of
/// the backend's table.
///
/// `machine` is the `LLVMTargetMachineRef` of a live target machine. LLVM's
/// header offers no public conversion back to `llvm::TargetMachine`; its own C
/// API converts with exactly this `reinterpret_cast`, so a handle is a
/// `TargetMachine *` by that API's construction and the cast below is the same
/// one. The feature tests in `src/machine/features.rs` read the table through
/// it and fail on any LLVM whose handle is something else. The strings are
/// valid for the duration of the callback only.
void axle_machine_features(LLVMTargetMachineRef machine, axle_feature_sink sink, void *context) {
  const auto *target_machine = reinterpret_cast<const llvm::TargetMachine *>(machine);
  const llvm::MCSubtargetInfo *info = target_machine->getMCSubtargetInfo();
  for (const auto &entry : info->getAllProcessorFeatures()) {
    const std::string name = llvm::StringRef(entry.Key).str();
    const std::string description = llvm::StringRef(entry.Desc).str();
    sink(context, name.c_str(), description.c_str());
  }
}

} // extern "C"
