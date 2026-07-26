// Project-Euler #4 generalised — palindromic products of two 4-digit
// numbers.
// Every product of a pair LOW <= a <= b <= HIGH is palindrome-tested (no
// `p > best` pre-filter), so the kernel is the reverse-digits loop over
// all ~40.5M products. All arithmetic is int64.
// Equivalent to euler4_palindrome_products.{axle,rs} — same bounds, same
// pair order, same test on every product, same three printed lines.
//
// Compile with:
//   clang++ -O3 -std=c++17 -o euler4_cpp_o3 euler4_palindrome_products.cpp

#include <cstdint>
#include <cstdio>

constexpr int64_t LOW = 1000;
constexpr int64_t HIGH = 9999;

static inline int64_t reverse_digits(int64_t n) {
    int64_t r = 0;
    int64_t x = n;
    while (x > 0) {
        r = r * 10 + x % 10;
        x = x / 10;
    }
    return r;
}

int main() {
    int64_t best = 0;
    int64_t count = 0;
    int64_t total = 0;

    for (int64_t a = LOW; a <= HIGH; ++a) {
        for (int64_t b = a; b <= HIGH; ++b) {
            int64_t p = a * b;
            if (p == reverse_digits(p)) {
                count += 1;
                total += p;
                if (p > best) {
                    best = p;
                }
            }
        }
    }

    printf("%lld\n", static_cast<long long>(best));
    printf("%lld\n", static_cast<long long>(count));
    printf("%lld\n", static_cast<long long>(total));
    return 0;
}
