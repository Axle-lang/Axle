// k-mer frequency counting on a synthetic 34 M-base DNA sequence.
// Equivalent to nucleotides.axle / nucleotides.rs (same N, same LCG
// seed, same output format).
//
// Uses C headers + extern "C" rather than the C++ STL so the build
// works with any clang/gcc version (MSVC STL pins minimum compiler
// versions that older clangs trip).
//
// Compile with:
//   clang++ -O3 -std=c++17 -o nucleotides_cpp_o3 nucleotides.cpp

#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>

constexpr int N = 34000000;

static inline int32_t lcg(int32_t state) {
    return state * 1664525 + 1013904223;
}

int main() {
    int32_t state = 12345;

    // DNA sequence — 34 M nucleotides as int32 (values 0..3).
    int32_t* seq = static_cast<int32_t*>(calloc(N, sizeof(int32_t)));
    for (int idx = 0; idx < N; ++idx) {
        state = lcg(state);
        seq[idx] = (state >> 30) & 3;
    }

    // 1-mer (4 bins)
    int32_t count1[4] = {0};
    for (int idx = 0; idx < N; ++idx) {
        count1[seq[idx]]++;
    }

    // 2-mer (16 bins)
    int32_t count2[16] = {0};
    for (int idx = 0; idx < N - 1; ++idx) {
        int32_t k = seq[idx] * 4 + seq[idx + 1];
        count2[k]++;
    }

    // 4-mer (256 bins)
    int32_t* count4 = static_cast<int32_t*>(calloc(256, sizeof(int32_t)));
    for (int idx = 0; idx < N - 3; ++idx) {
        int32_t k = seq[idx] * 64 + seq[idx + 1] * 16 + seq[idx + 2] * 4 + seq[idx + 3];
        count4[k]++;
    }

    // 6-mer (4096 bins, 16 KiB)
    int32_t* count6 = static_cast<int32_t*>(calloc(4096, sizeof(int32_t)));
    for (int idx = 0; idx < N - 5; ++idx) {
        int32_t k = seq[idx] * 1024 + seq[idx + 1] * 256 + seq[idx + 2] * 64
                  + seq[idx + 3] * 16 + seq[idx + 4] * 4 + seq[idx + 5];
        count6[k]++;
    }

    // 8-mer (65536 bins, 256 KiB → L2)
    int32_t* count8 = static_cast<int32_t*>(calloc(65536, sizeof(int32_t)));
    for (int idx = 0; idx < N - 7; ++idx) {
        int32_t k = seq[idx] * 16384 + seq[idx + 1] * 4096 + seq[idx + 2] * 1024
                  + seq[idx + 3] * 256 + seq[idx + 4] * 64 + seq[idx + 5] * 16
                  + seq[idx + 6] * 4 + seq[idx + 7];
        count8[k]++;
    }

    int32_t sum1 = 0; for (int i = 0; i < 4; ++i) sum1 += count1[i];
    int32_t sum2 = 0; for (int i = 0; i < 16; ++i) sum2 += count2[i];
    int32_t sum4 = 0; for (int i = 0; i < 256; ++i) sum4 += count4[i];
    int32_t sum6 = 0; for (int i = 0; i < 4096; ++i) sum6 += count6[i];
    int32_t sum8 = 0; for (int i = 0; i < 65536; ++i) sum8 += count8[i];

    printf("%d\n", sum1);
    printf("%d\n", sum2);
    printf("%d\n", sum4);
    printf("%d\n", sum6);
    printf("%d\n", sum8);
    printf("%d\n", count1[0]);
    printf("%d\n", count2[5]);
    printf("%d\n", count4[100]);
    printf("%d\n", count6[1000]);
    printf("%d\n", count8[12345]);
    printf("Done!\n");

    return 0;
}
