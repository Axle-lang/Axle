// Mirror of shared_rc_micro.axle — a genuine per-iteration retain/release
// the optimiser cannot elide, through a hand-rolled non-atomic refcount
// instead of std::shared_ptr.
//
// std::shared_ptr's control block always uses atomic refcounts, which
// would make this bench measure "atomic vs. non-atomic" rather than
// language speed. NodeRef below is a minimal intrusive smart pointer:
// the count lives on the pointee itself, and every increment/decrement
// is a plain `++` / `--` with no atomics — the same non-atomic shape
// Axle's thread_locality proof gives Shared<Node> here.
//
// Each iteration allocates a fresh Node, aliases it (retain), reads both
// the alias and the outer `prev` the previous iteration published, then
// hands the new node to `prev` (releasing the previous node). The
// cross-iteration `prev` keeps the node's address observed a step later,
// so clang cannot fold the allocation away — the same non-elidable shape
// the Axle and Rust siblings measure.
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

// Intrusive, non-atomic shared pointer. Construction takes ownership of a
// fresh Node (refcount already 1); copying bumps the count; copy-assign
// retains the new pointee then releases the old; the destructor
// decrements and frees on the last-strong drop.
struct NodeRef {
    Node *ptr;

    explicit NodeRef(Node *p) : ptr(p) {}
    NodeRef(const NodeRef &other) : ptr(other.ptr) { ptr->refcount++; }
    NodeRef &operator=(const NodeRef &other) {
        if (this != &other) {
            other.ptr->refcount++;
            if (--ptr->refcount == 0) delete ptr;
            ptr = other.ptr;
        }
        return *this;
    }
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

NOINLINE static int64_t run(int64_t n) {
    NodeRef prev(new Node(0));
    int64_t acc = 0;
    int64_t state = 88172645463325252LL;
    for (int64_t i = 1; i <= n; ++i) {
        state = state * 6364136223846793005LL + 1442695040888963407LL;
        NodeRef cur(new Node(state));
        NodeRef alias = cur;
        acc = acc + prev->value + alias->value;
        prev = cur;
    }
    return acc;
}

int main(int argc, char **) {
    int64_t n = 5000000 + (int64_t)argc;
    printf("%lld\n", (long long)run(n));
    return 0;
}
