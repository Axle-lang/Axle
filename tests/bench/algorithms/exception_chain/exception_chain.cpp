// Equivalent to exception_chain.axle: a failure raised three calls below the
// handler, one iteration in sixteen, as a C++ exception.
#include <cstdint>
#include <cstdio>
#include <stdexcept>

struct Odd : std::runtime_error {
    explicit Odd(const char *m) : std::runtime_error(m) {}
};

__attribute__((noinline)) static int64_t leaf(int64_t n) {
    if (n % 16 == 0) {
        throw Odd("sixteenth");
    }
    return n * 3 + 1;
}

__attribute__((noinline)) static int64_t middle(int64_t n) { return leaf(n) + 2; }

__attribute__((noinline)) static int64_t top(int64_t n) { return middle(n) ^ 5; }

__attribute__((noinline)) static int64_t attempt(int64_t n) {
    try {
        return top(n);
    } catch (const Odd &) {
        return -1;
    }
}

int main() {
    int64_t sum = 0;
    for (int64_t i = 1; i <= 10000000; i++) {
        sum += attempt(i);
    }
    std::printf("%lld\n", static_cast<long long>(sum));
    return 0;
}
