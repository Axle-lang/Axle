// Project-Euler #20 generalised — digit sum of N! for a large N.
// N! is held as a little-endian decimal big-integer (one digit per int32
// slot) and multiplied in place by k = 2, 3, …, N with an explicit carry
// chain — the measured kernel. Prints the digit count of N!, then the
// digit sum.
// Equivalent to euler20_factorial_digit_sum.{axle,rs} — same N, same
// digit-array capacity, same carry loop, same two printed lines.
//
// Uses C headers + calloc rather than the STL so the build works with any
// clang/gcc.
//
// Compile with:
//   clang++ -O3 -std=c++17 -o euler20_cpp_o3 euler20_factorial_digit_sum.cpp

#include <cstdint>
#include <cstdio>
#include <cstdlib>

constexpr int32_t N = 10000;
constexpr int32_t CAP = 40000;

int main() {
    int* digits = static_cast<int*>(calloc(CAP, sizeof(int)));
    digits[0] = 1;
    int32_t len = 1;

    for (int32_t k = 2; k <= N; ++k) {
        int32_t carry = 0;
        for (int32_t i = 0; i < len; ++i) {
            int32_t v = digits[i] * k + carry;
            digits[i] = v % 10;
            carry = v / 10;
        }
        while (carry > 0) {
            digits[len] = carry % 10;
            carry = carry / 10;
            len += 1;
        }
    }

    int64_t sum = 0;
    for (int32_t j = 0; j < len; ++j) {
        sum += static_cast<int64_t>(digits[j]);
    }

    printf("%d\n", len);
    printf("%lld\n", static_cast<long long>(sum));
    return 0;
}
