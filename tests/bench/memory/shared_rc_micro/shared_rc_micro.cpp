// Mirror of shared_rc_micro.axle — per-call alloc + alias + drop, but
// through a hand-rolled non-atomic refcount instead of std::shared_ptr.
//
// std::shared_ptr's control block always uses atomic refcounts, which
// would make this bench measure "atomic vs. non-atomic" rather than
// language speed. NodeRef below is a minimal intrusive smart pointer:
// the count lives on the pointee itself, and every increment/decrement
// is a plain `++` / `--` with no atomics — the same non-atomic shape
// Axle's thread_locality proof gives Shared<Node> here.
//
// Compile with:
//   clang++ -O3 -std=c++17 -o shared_rc_micro_cpp_o3 shared_rc_micro.cpp

#include <stdint.h>
#include <stdio.h>

struct Node {
    int64_t value;
    int64_t refcount;
    explicit Node(int64_t v) : value(v), refcount(1) {}
};

// Intrusive, non-atomic shared pointer. Construction takes ownership of
// a fresh Node (refcount already 1); copying bumps the count; the
// destructor decrements and frees on the last-strong drop.
struct NodeRef {
    Node *ptr;

    explicit NodeRef(Node *p) : ptr(p) {}
    NodeRef(const NodeRef &other) : ptr(other.ptr) { ptr->refcount++; }
    NodeRef &operator=(const NodeRef &) = delete;
    ~NodeRef() {
        if (--ptr->refcount == 0) delete ptr;
    }
    Node *operator->() const { return ptr; }
};

#if defined(__clang__) || defined(__GNUC__)
#  define NOINLINE __attribute__((noinline))
#elif defined(_MSC_VER)
#  define NOINLINE __declspec(noinline)
#else
#  define NOINLINE
#endif

NOINLINE static int64_t one_step(int64_t seed, int64_t acc) {
    NodeRef n(new Node(seed));
    NodeRef alias = n;
    int64_t v = alias->value;
    return acc + v;
}

int main(int argc, char**) {
    int64_t n = 5000000 + (int64_t)argc;
    int64_t total = 0;
    int64_t state = 88172645463325252LL;
    for (int64_t i = 0; i < n; ++i) {
        state = state * 6364136223846793005LL + 1442695040888963407LL;
        total = one_step(state, total);
    }
    printf("%lld\n", (long long)total);
    return 0;
}
