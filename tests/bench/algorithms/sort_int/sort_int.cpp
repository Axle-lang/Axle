// Sort 2,000,000 i64 via a hand-written LSD radix sort — the same-algorithm
// baseline for sort_int.axle / sort_int.rs. See sort_int.axle for the full
// bench description.
//
// Compile with:
//   clang++ -O3 -std=c++17 -o sort_int_cpp_o3 sort_int.cpp

#include <cstdint>
#include <cstdio>
#include <vector>
#include <utility>

int main() {
    const int64_t n = 2000000;
    std::vector<int64_t> v;
    v.reserve(n);
    int64_t seed = 12345;
    for (int64_t i = 0; i < n; i++) {
        seed = (seed * 48271) % 2147483647;
        v.push_back(seed % 1000000);
    }

    // LSD radix sort, 8-bit digits. Every value is non-negative, so there
    // is no sign bit to flip: the max value tells us exactly which bytes
    // are significant, and any higher byte is zero for every element and
    // earns no pass.
    int64_t max_val = 0;
    for (int64_t i = 0; i < n; i++) {
        if (v[i] > max_val) max_val = v[i];
    }

    std::vector<int64_t> scratch(n);
    int64_t *src = v.data();
    int64_t *dst = scratch.data();
    for (int byte_idx = 0; byte_idx < 8; byte_idx++) {
        int shift = byte_idx * 8;
        if ((static_cast<uint64_t>(max_val) >> shift) == 0) break;

        int64_t count[256] = {0};
        for (int64_t i = 0; i < n; i++) {
            int b = static_cast<int>((src[i] >> shift) & 255);
            count[b]++;
        }
        int64_t offset = 0;
        for (int d = 0; d < 256; d++) {
            int64_t c = count[d];
            count[d] = offset;
            offset += c;
        }
        for (int64_t i = 0; i < n; i++) {
            int b = static_cast<int>((src[i] >> shift) & 255);
            dst[count[b]++] = src[i];
        }
        std::swap(src, dst);
    }

    int64_t sum = 0;
    for (int64_t i = 0; i < n; i++) sum += src[i];
    printf("%lld\n", (long long)sum);
    printf("%lld\n", (long long)src[0]);
    printf("%lld\n", (long long)src[n / 2]);
    printf("%lld\n", (long long)src[n - 1]);
    return 0;
}
