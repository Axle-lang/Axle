// Mirror of arena_micro.axle — per-call nested allocation.
//
// `one_step` allocates two `Wrap`s, combines their values into a `Pair`,
// then frees both `Wrap`s. C++ has no arena tier, so this is the
// baseline paired `new` / `delete` per call that the Axle sibling's
// `axle_arena_allocate` / `axle_arena_reset_to_mark` bump-allocator pair
// is measured against — same two allocations, same per-call lifetime.
//
// Compile with:
//   clang++ -O3 -std=c++17 -o arena_micro_cpp_o3 arena_micro.cpp

#include <stdio.h>
#include <stdint.h>

struct Wrap {
    int64_t value;
    explicit Wrap(int64_t v) : value(v) {}
};

struct Pair {
    Wrap* a;
    Wrap* b;
    Pair(Wrap* x, Wrap* y) : a(x), b(y) {}
};

// `__declspec(noinline)` on MSVC / `__attribute__((noinline))` on
// clang+gcc — prevents the optimiser from folding `one_step` into
// `main`'s loop and trivially eliding both allocations.
#if defined(__clang__) || defined(__GNUC__)
#  define NOINLINE __attribute__((noinline))
#elif defined(_MSC_VER)
#  define NOINLINE __declspec(noinline)
#else
#  define NOINLINE
#endif

NOINLINE static int64_t one_step(int64_t seed, int64_t acc) {
    int64_t r1 = seed * 6364136223846793005LL + 1442695040888963407LL;
    int64_t r2 = r1   * 6364136223846793005LL + 1442695040888963407LL;
    Wrap* w1 = new Wrap(r1);
    Wrap* w2 = new Wrap(r2);
    Pair  p(w1, w2);
    int64_t out = acc + p.a->value + p.b->value;
    delete w2;
    delete w1;
    return out;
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
