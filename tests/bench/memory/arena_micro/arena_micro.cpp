// Mirror of arena_micro.axle — a real per-iteration allocation.
//
// Each iteration allocates a `Node` and publishes it to `prev`, read back
// the next iteration through `prev->value`. The cross-iteration alias means
// the object's address is observed a step later, so the compiler cannot
// elide the `new` — this is genuine allocation, the baseline the Axle
// sibling's arena bump-allocator is measured against. `prev` is freed as
// the alias drops it, so live memory stays O(1) (paired `new`/`delete` per
// iteration) — the arena sibling instead bumps without a per-object free
// and reclaims the whole run at scope exit.
//
// Compile with:
//   clang++ -O3 -std=c++17 -o arena_micro_cpp_o3 arena_micro.cpp

#include <stdio.h>
#include <stdint.h>

struct Node {
    int64_t value;
    explicit Node(int64_t v) : value(v) {}
};

// `__declspec(noinline)` on MSVC / `__attribute__((noinline))` on
// clang+gcc — prevents the optimiser from folding `run` into `main` and
// reasoning the allocations away.
#if defined(__clang__) || defined(__GNUC__)
#  define NOINLINE __attribute__((noinline))
#elif defined(_MSC_VER)
#  define NOINLINE __declspec(noinline)
#else
#  define NOINLINE
#endif

NOINLINE static int64_t run(int64_t n) {
    Node* prev = new Node(0);
    int64_t acc = 0;
    int64_t state = 88172645463325252LL;
    for (int64_t i = 1; i <= n; ++i) {
        state = state * 6364136223846793005LL + 1442695040888963407LL;
        Node* cur = new Node(state);
        acc += prev->value;
        delete prev;
        prev = cur;
    }
    delete prev;
    return acc;
}

int main(int argc, char**) {
    printf("%lld\n", (long long)run(5000000 + (int64_t)argc));
    return 0;
}
