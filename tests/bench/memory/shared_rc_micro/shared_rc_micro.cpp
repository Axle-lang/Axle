// Mirror of shared_rc_micro.axle — per-call shared_ptr alloc + copy + drop.
//
// `std::shared_ptr<T>`'s control block always uses atomic refcounts (no
// thread-local-proven fast path in the standard), so this is the
// unconditional-atomic-tax baseline the Axle sample's thread_locality
// promotion is measured against.

#include <memory>
#include <stdint.h>
#include <stdio.h>

struct Node {
    int64_t value;
    explicit Node(int64_t v) : value(v) {}
};

#if defined(__clang__) || defined(__GNUC__)
#  define NOINLINE __attribute__((noinline))
#elif defined(_MSC_VER)
#  define NOINLINE __declspec(noinline)
#else
#  define NOINLINE
#endif

NOINLINE static int64_t one_step(int64_t seed, int64_t acc) {
    auto n = std::make_shared<Node>(seed);
    auto alias = n;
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
