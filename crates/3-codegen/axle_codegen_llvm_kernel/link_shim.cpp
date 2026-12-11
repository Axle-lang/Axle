// Folding a bitcode blob into a module by need, laid out as a whole fold would
// lay it out.
//
// A whole fold (`LLVMLinkModules2`) parses every body of the blob and copies
// every definition, and `globaldce` then deletes what the program never
// reaches. The blobs this serves are libraries — most of each is unreached by
// any one program — so nearly all of that parse is thrown away. Here the blob
// is read lazily and linked with `Linker::LinkOnlyNeeded`: a body is parsed
// only when something in the module names it.
//
// What must not change is the module that comes out, and the fold's order is
// part of it: it is the order the object file lays code and data out in. A
// whole fold creates the blob's symbols in a fixed order that depends on the
// blob alone — every definition is created afresh, whatever the destination
// declares — and a blob written in that order (see `canonical_link_order` on
// the Rust side) reproduces it: its own list order *is* the creation order.
// A fold by need creates a subset, in the order references were chased, so the
// created symbols are put back in blob order afterwards.
//
// Two calls, because the native leaves are folded between the two: a symbol a
// leaf declares that the whole fold would have created from the blob belongs
// at the blob's position, not after the leaves. `axle_link_needed` links and
// returns the order it saw; `axle_link_needed_finish` restores that order and
// frees it.
//
// Local names. A private or internal symbol of the blob is renamed to a unique
// placeholder for the duration, so the linker's collision renaming cannot make
// it unfindable; the original name is restored in final order. The numeric
// suffix LLVM then gives a colliding local can differ from the whole fold's —
// the counter behind it counts collisions the fold by need never has — which
// changes the text of a private name and nothing a linker or loader reads.
//
// C++ exceptions stop at `catch (...)` for the reason `lld_shim.cpp` gives.

#include "llvm/ADT/StringMap.h"
#include "llvm/Bitcode/BitcodeReader.h"
#include "llvm/IR/Function.h"
#include "llvm/IR/GlobalVariable.h"
#include "llvm/IR/LLVMContext.h"
#include "llvm/IR/Module.h"
#include "llvm/Linker/Linker.h"
#include "llvm/Support/Error.h"
#include "llvm/Support/MemoryBuffer.h"

#include <algorithm>
#include <climits>
#include <cstdlib>
#include <cstring>
#include <memory>
#include <string>
#include <tuple>
#include <utility>
#include <vector>

using namespace llvm;

namespace {

/// Where the whole fold creates a symbol: which blob, and where in that blob's
/// list. `defined` says whether that blob defines it — a definition is created
/// where its defining blob puts it, even if an earlier blob declared it first.
struct Rank {
  unsigned blob;
  unsigned index;
  bool defined;
};

/// Name of the placeholder a local symbol carries while the blobs are linked.
std::string placeholder(char kind, unsigned blob, unsigned index) {
  return std::string("\x01axle.by-need.") + kind + "." + std::to_string(blob) + "." +
         std::to_string(index);
}

/// How a blob declares a function it does not define.
///
/// A whole fold creates that declaration from the blob, and a later fold that
/// names the function reuses it; a fold by need that never reached it leaves
/// the later fold to create its own, carrying the later fold's attributes. The
/// shape is what makes the later declaration the blob's again.
struct DeclShape {
  FunctionType *type;
  AttributeList attributes;
  GlobalValue::UnnamedAddr unnamed_addr;
  CallingConv::ID calling_conv;
  GlobalValue::VisibilityTypes visibility;
  GlobalValue::DLLStorageClassTypes dll_storage;
  bool dso_local;
};

/// What `axle_link_needed` hands to `axle_link_needed_finish`.
///
/// The marks are sentinels of their own, never a symbol the module already
/// had: the fold erases every declaration a blob defines, so the last symbol
/// before the fold is not a position that survives it.
struct Order {
  StringMap<Rank> functions;
  StringMap<Rank> globals;
  /// The first blob declaration of each function no blob defines.
  StringMap<DeclShape> declarations;
  /// Placeholder → original name.
  StringMap<std::string> locals;
  /// Everything after these was created by the fold (or later).
  Function *function_mark = nullptr;
  GlobalVariable *global_mark = nullptr;
  /// Everything after these was created after the fold.
  Function *function_end = nullptr;
  GlobalVariable *global_end = nullptr;
};

/// A declaration no blob names, appended to mark a position in `dest`'s lists.
std::pair<Function *, GlobalVariable *> place_marks(Module &dest, const char *which) {
  std::string name = std::string("\x01axle.by-need.mark.") + which;
  Function *f = Function::Create(FunctionType::get(Type::getVoidTy(dest.getContext()), false),
                                 GlobalValue::ExternalLinkage, name + ".f", &dest);
  auto *g = new GlobalVariable(dest, Type::getInt8Ty(dest.getContext()), false,
                               GlobalValue::ExternalLinkage, nullptr, name + ".g");
  return {f, g};
}

void note(StringMap<Rank> &ranks, StringRef name, Rank rank) {
  auto [it, fresh] = ranks.try_emplace(name, rank);
  if (!fresh && !it->second.defined && rank.defined) {
    it->second = rank;
  }
}

/// A linkage whose fold by need could keep a different set than the whole fold
/// followed by internalize and `globaldce`: anything but a plain external or
/// local symbol.
bool linkage_folds_by_need(const GlobalValue &gv) {
  return gv.hasExternalLinkage() || gv.hasLocalLinkage();
}

bool blob_folds_by_need(const Module &m) {
  if (!m.alias_empty() || !m.ifunc_empty() || !m.getComdatSymbolTable().empty()) {
    return false;
  }
  for (const Function &f : m) {
    if (!linkage_folds_by_need(f)) {
      return false;
    }
  }
  for (const GlobalVariable &g : m.globals()) {
    if (!linkage_folds_by_need(g)) {
      return false;
    }
  }
  return true;
}

/// Declare `name` in `dest` as `blob` defines it, so the fold by need treats it
/// as needed. What the destination keeps visible must be kept from the blob
/// whether or not anything in the module calls it — the whole fold does.
void declare_kept(Module &dest, const Module &blob, StringRef name) {
  if (dest.getNamedValue(name) != nullptr) {
    return;
  }
  if (const Function *f = blob.getFunction(name); f != nullptr && !f->isDeclaration()) {
    Function::Create(f->getFunctionType(), GlobalValue::ExternalLinkage, f->getAddressSpace(),
                     name, &dest);
    return;
  }
  if (const GlobalVariable *g = blob.getNamedGlobal(name); g != nullptr && !g->isDeclaration()) {
    new GlobalVariable(dest, g->getValueType(), g->isConstant(), GlobalValue::ExternalLinkage,
                       nullptr, name, nullptr, g->getThreadLocalMode(), g->getAddressSpace());
  }
}

/// Put every symbol created after `start` back where the whole fold creates it.
///
/// Ranked in blob order: whatever the fold created (between `start` and `end`),
/// and any later declaration the fold would have created from a blob. The
/// rest — definitions a later fold created, and declarations no blob names —
/// keep their relative order after them, as they do after a whole fold. The
/// marks themselves are left out.
///
/// `adopted` receives the declarations created after the fold that are ranked
/// here — the ones a whole fold would have created from a blob.
template <typename T, typename List>
std::vector<T *> restored(List &&list, T *start, T *end, const StringMap<Rank> &ranks,
                          std::vector<T *> &adopted) {
  std::vector<std::pair<const Rank *, T *>> ranked;
  std::vector<T *> rest;
  bool past_start = false;
  bool past_end = false;
  for (T &item : list) {
    if (&item == start) {
      past_start = true;
      continue;
    }
    if (&item == end) {
      past_end = true;
      continue;
    }
    if (!past_start) {
      continue;
    }
    auto found = ranks.find(item.getName());
    if (found != ranks.end() && (!past_end || item.isDeclaration())) {
      ranked.push_back({&found->second, &item});
      if (past_end) {
        adopted.push_back(&item);
      }
    } else {
      rest.push_back(&item);
    }
  }
  std::stable_sort(ranked.begin(), ranked.end(), [](const auto &a, const auto &b) {
    return std::make_pair(a.first->blob, a.first->index) <
           std::make_pair(b.first->blob, b.first->index);
  });
  std::vector<T *> out;
  out.reserve(ranked.size() + rest.size());
  for (auto &[rank, item] : ranked) {
    out.push_back(item);
  }
  out.insert(out.end(), rest.begin(), rest.end());
  return out;
}

char *dup_message(const std::string &text) {
  char *buf = static_cast<char *>(std::malloc(text.size() + 1));
  if (buf != nullptr) {
    std::memcpy(buf, text.data(), text.size());
    buf[text.size()] = '\0';
  }
  return buf;
}

/// How a fold by need ended. Spelled out rather than read off a null handle
/// and a null message: a message that could not be allocated would otherwise
/// read as "declined, `dest` untouched" over a module already half folded.
enum LinkStatus : int {
  AXLE_LINK_FOLDED = 0,
  AXLE_LINK_DECLINED = 1,
  AXLE_LINK_PARSE_FAILED = 2,
  AXLE_LINK_LINK_FAILED = 3,
};

/// The fold's order on success; otherwise null, with `status` saying why and
/// `why` the text of a failure.
Order *link_needed(Module &dest, const char *const *blobs, const size_t *lens, size_t count,
                   const char *const *keep, size_t keep_count, LinkStatus &status,
                   std::string &why) {
  LLVMContext &ctx = dest.getContext();
  std::vector<std::unique_ptr<Module>> lazy;
  for (size_t b = 0; b < count; ++b) {
    auto buffer = MemoryBuffer::getMemBuffer(StringRef(blobs[b], lens[b]), "extra-bitcode",
                                             /*RequiresNullTerminator=*/false);
    Expected<std::unique_ptr<Module>> m = getOwningLazyBitcodeModule(std::move(buffer), ctx);
    if (!m) {
      status = AXLE_LINK_PARSE_FAILED;
      why = "bitcode blob #" + std::to_string(b) + ": " + toString(m.takeError());
      return nullptr;
    }
    if (!blob_folds_by_need(**m)) {
      status = AXLE_LINK_DECLINED;
      return nullptr;
    }
    lazy.push_back(std::move(*m));
  }

  auto order = std::make_unique<Order>();
  for (unsigned b = 0; b < lazy.size(); ++b) {
    unsigned index = 0;
    for (Function &f : *lazy[b]) {
      if (f.hasLocalLinkage()) {
        std::string held = placeholder('f', b, index);
        order->locals[held] = f.getName().str();
        f.setName(held);
      }
      note(order->functions, f.getName(), Rank{b, index, !f.isDeclaration()});
      if (f.isDeclaration()) {
        order->declarations.try_emplace(
            f.getName(), DeclShape{f.getFunctionType(), f.getAttributes(), f.getUnnamedAddr(),
                                   f.getCallingConv(), f.getVisibility(),
                                   f.getDLLStorageClass(), f.isDSOLocal()});
      }
      ++index;
    }
    index = 0;
    for (GlobalVariable &g : lazy[b]->globals()) {
      if (g.hasLocalLinkage()) {
        std::string held = placeholder('g', b, index);
        order->locals[held] = g.getName().str();
        g.setName(held);
      }
      note(order->globals, g.getName(), Rank{b, index, !g.isDeclaration()});
      ++index;
    }
  }
  for (size_t k = 0; k < keep_count; ++k) {
    for (const auto &blob : lazy) {
      declare_kept(dest, *blob, keep[k]);
    }
  }
  std::tie(order->function_mark, order->global_mark) = place_marks(dest, "start");

  for (size_t b = 0; b < lazy.size(); ++b) {
    if (Linker::linkModules(dest, std::move(lazy[b]), Linker::Flags::LinkOnlyNeeded)) {
      status = AXLE_LINK_LINK_FAILED;
      why = "the linker refused bitcode blob #" + std::to_string(b);
      return nullptr;
    }
  }
  std::tie(order->function_end, order->global_end) = place_marks(dest, "end");
  status = AXLE_LINK_FOLDED;
  return order.release();
}

/// Give `f` the shape its blob declares it with — what it would carry had the
/// whole fold created it and the later fold reused it.
void adopt_shape(Function &f, const DeclShape &shape) {
  if (f.getFunctionType() != shape.type) {
    return;
  }
  f.setAttributes(shape.attributes);
  f.setUnnamedAddr(shape.unnamed_addr);
  f.setCallingConv(shape.calling_conv);
  f.setVisibility(shape.visibility);
  f.setDLLStorageClass(shape.dll_storage);
  f.setDSOLocal(shape.dso_local);
}

/// The message a declaration of a blob-defined symbol earns: the fold by need
/// never reached the definition, where a whole fold would hold it.
std::string missed_definition(StringRef name) {
  return "the module names `" + name.str() +
         "`, which a bitcode blob defines but the fold by need did not reach";
}

/// The first declaration left in `dest` for a symbol some blob defines, or an
/// empty name.
///
/// Asked of the whole module, not only of what the later folds created: a blob
/// folded after another can name a definition of the earlier one that nothing
/// had reached yet, and that declaration is created inside the fold, between
/// the marks, after the earlier blob was already consumed. A whole fold holds
/// every such body; a declaration of one here would be resolved elsewhere.
std::string missed_by_the_fold(Module &dest, const Order &order) {
  for (const Function &f : dest) {
    if (f.isDeclaration() && order.functions.lookup(f.getName()).defined) {
      return f.getName().str();
    }
  }
  for (const GlobalVariable &g : dest.globals()) {
    if (g.isDeclaration() && order.globals.lookup(g.getName()).defined) {
      return g.getName().str();
    }
  }
  return std::string();
}

std::string finish(Module &dest, Order &order) {
  if (std::string missed = missed_by_the_fold(dest, order); !missed.empty()) {
    return missed_definition(missed);
  }
  std::vector<Function *> adopted_functions;
  std::vector<Function *> functions =
      restored(dest.getFunctionList(), order.function_mark, order.function_end, order.functions,
               adopted_functions);
  std::vector<GlobalVariable *> adopted_globals;
  std::vector<GlobalVariable *> globals = restored(
      dest.globals(), order.global_mark, order.global_end, order.globals, adopted_globals);
  for (Function *f : adopted_functions) {
    if (auto shape = order.declarations.find(f->getName()); shape != order.declarations.end()) {
      adopt_shape(*f, shape->second);
    }
  }
  for (Function *f : functions) {
    f->removeFromParent();
    dest.getFunctionList().push_back(f);
  }
  for (GlobalVariable *g : globals) {
    g->removeFromParent();
    dest.insertGlobalVariable(g);
  }
  order.function_mark->eraseFromParent();
  order.function_end->eraseFromParent();
  order.global_mark->eraseFromParent();
  order.global_end->eraseFromParent();
  for (Function *f : functions) {
    if (auto original = order.locals.find(f->getName()); original != order.locals.end()) {
      f->setName(original->second);
    }
  }
  for (GlobalVariable *g : globals) {
    if (auto original = order.locals.find(g->getName()); original != order.locals.end()) {
      g->setName(original->second);
    }
  }
  return std::string();
}

} // namespace

extern "C" {

/// Fold `count` bitcode blobs into `dest` by need, in order.
///
/// Returns a `LinkStatus`. `AXLE_LINK_FOLDED` sets `*order` to the handle to
/// pass to `axle_link_needed_finish` once every later fold into `dest` is done.
/// `AXLE_LINK_DECLINED` means the blobs hold a shape a fold by need could keep
/// differently, and `dest` is untouched: the caller folds them whole. Either
/// failure may set `*message`, which the caller frees with
/// `axle_link_free_message`; `dest` is then partly folded.
///
/// `keep` names the symbols `dest` must keep visible: each is folded in if a
/// blob defines it, whether or not anything in `dest` names it.
int axle_link_needed(void *dest, const char *const *blobs, const size_t *lens, size_t count,
                     const char *const *keep, size_t keep_count, void **order, char **message) {
  *order = nullptr;
  *message = nullptr;
  LinkStatus status = AXLE_LINK_LINK_FAILED;
  try {
    std::string why;
    *order = link_needed(*static_cast<Module *>(dest), blobs, lens, count, keep, keep_count,
                         status, why);
    if (!why.empty()) {
      *message = dup_message(why);
    }
  } catch (...) {
    *message = dup_message("a C++ exception escaped the bitcode fold");
  }
  return status;
}

/// Lay the symbols the fold created out as a whole fold would have, restore
/// their names, and free `order`. Returns null on success, or a message the
/// caller frees with `axle_link_free_message`; the module is then abandoned.
char *axle_link_needed_finish(void *dest, void *order) {
  std::unique_ptr<Order> owned(static_cast<Order *>(order));
  try {
    std::string why = finish(*static_cast<Module *>(dest), *owned);
    return why.empty() ? nullptr : dup_message(why);
  } catch (...) {
    return dup_message("a C++ exception escaped the bitcode fold's layout");
  }
}

/// Free `order` without laying anything out: the fold was abandoned before it
/// was finished, and so is the module it folded into.
void axle_link_needed_discard(void *order) { delete static_cast<Order *>(order); }

/// Free a message `axle_link_needed` returned.
void axle_link_free_message(char *message) { std::free(message); }

} // extern "C"
