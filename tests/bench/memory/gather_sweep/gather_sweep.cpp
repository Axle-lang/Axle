// Mirror of gather_sweep.axle — one scattered read, swept across the cache
// hierarchy.
//
// The point of the pair is the *shape of the two curves*, not either endpoint:
// a gather over a table that fits L1 is bounded by the dependent chain
// `index -> load -> accumulate`, and the same gather past L3 is bounded by
// memory latency. Whether Axle pays more than C++ for the second is a question
// about how the curves diverge.
//
// Kept deliberately identical to the Axle sibling: the same five sizes, the
// same xorshift index walk, the same fixed iteration count, the same
// picoseconds-per-element report. `acc` is printed rather than folded into the
// timing — an expression a constant-fold proves zero takes the whole
// accumulation with it, which is how the first draft of the Axle sibling came
// to measure five eliminated loops.
//
// Compile with:
//   clang++ -O3 -std=c++17 -march=native -o gather_sweep_cpp_o3 gather_sweep.cpp

#include <stdio.h>
#include <stdint.h>
#include <stdlib.h>
#include <chrono>

// Element counts, 8 bytes each: 64 B, 16 KiB, 256 KiB, 4 MiB, 64 MiB.
static const int64_t SIZE_L1 = 8;
static const int64_t SIZE_L2 = 2048;
static const int64_t SIZE_L3 = 32768;
static const int64_t SIZE_BIG = 524288;
static const int64_t SIZE_RAM = 8388608;

// Held fixed across every size, so picoseconds/element compare directly.
static const int64_t ITERS = 20000000;

static int64_t now_ns() {
    using namespace std::chrono;
    return duration_cast<nanoseconds>(steady_clock::now().time_since_epoch()).count();
}

static int64_t measure(int64_t len, int64_t seed) {
    int64_t* table = (int64_t*)malloc((size_t)len * sizeof(int64_t));

    for (int64_t i = 0; i < len; i++) {
        table[i] = i * 2654435761 + 1;
    }

    // `len` is a power of two, so the index wraps with an `and` rather than a
    // division — the loop measures the memory system, not the modulo.
    const int64_t mask = len - 1;
    int64_t acc = 0;
    uint64_t state = (uint64_t)seed;
    const int64_t start = now_ns();
    for (int64_t k = 0; k < ITERS; k++) {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        acc += table[state & (uint64_t)mask];
    }
    const int64_t elapsed = now_ns() - start;

    free(table);
    printf("%lld\n", (long long)(elapsed * 1000 / ITERS));
    return acc;
}

int main(int argc, char** argv) {
    (void)argv;
    // `argc` is opaque to the optimiser, so the seed is not a constant and the
    // sweep cannot be evaluated at compile time.
    const int64_t seed = 88172645463325252 + (int64_t)argc;
    int64_t sink = 0;

    sink += measure(SIZE_L1, seed);
    sink += measure(SIZE_L2, seed);
    sink += measure(SIZE_L3, seed);
    sink += measure(SIZE_BIG, seed);
    sink += measure(SIZE_RAM, seed);

    printf("%lld\n", (long long)sink);
    return 0;
}
