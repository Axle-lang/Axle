// LZW compression — the dictionary coder behind GIF, TIFF and `compress`,
// and the classic "growing hash map keyed by (prefix, symbol)" workload.
//
// The input is a synthetic 27-symbol stream: four symbols out of five are
// copied from LAG positions back, the fifth is fresh LCG noise — long
// recurring runs broken by novelty, which is what makes the dictionary
// grow instead of staying near-empty (random) or saturating (periodic).
// It is generated in memory, so there is no I/O. The coder is textbook
// LZW: dictionary keyed
// by `prefix_code * 256 + symbol`, codes 0..255 implicit, on a miss emit
// the prefix / add the extension / restart at the current symbol. The
// dictionary is never reset and grows to ~1M entries.
//
// Fair-play notes: same input stream, same key encoding, same emit rule,
// one map lookup per symbol and one insert per emitted code in all three
// languages, each using its own stdlib hash map.
//
// Equivalent to lzw_compress.{axle,rs} — same three printed lines (emitted
// codes, dictionary size, rolling checksum of the code stream).
//
// Compile with:
//   clang++ -O3 -std=c++17 -o lzw_compress_cpp_o3 lzw_compress.cpp

#include <cstdint>
#include <cstdio>
#include <unordered_map>
#include <vector>

constexpr int64_t L = 4000000;
constexpr int64_t ALPHA = 27;
constexpr int64_t LAG = 4096;
constexpr int64_t MODULUS = 1000000007;

int main() {
    std::vector<int32_t> data(static_cast<size_t>(L), 0);
    int64_t seed = 13579;
    for (int64_t i = 0; i < L; ++i) {
        seed = (seed * 48271) % 2147483647;
        if (i < LAG || seed % 5 == 0) {
            data[static_cast<size_t>(i)] = static_cast<int32_t>(seed % ALPHA);
        } else {
            data[static_cast<size_t>(i)] = data[static_cast<size_t>(i - LAG)];
        }
    }

    std::unordered_map<int64_t, int64_t> dict;
    int64_t next_code = 256;

    int64_t emitted = 0;
    int64_t checksum = 0;

    int64_t cur = data[0];
    for (int64_t k = 1; k < L; ++k) {
        int64_t sym = data[static_cast<size_t>(k)];
        int64_t key = cur * 256 + sym;
        auto it = dict.find(key);
        if (it != dict.end()) {
            cur = it->second;
        } else {
            emitted += 1;
            checksum = (checksum * 31 + cur) % MODULUS;
            dict[key] = next_code;
            next_code += 1;
            cur = sym;
        }
    }

    emitted += 1;
    checksum = (checksum * 31 + cur) % MODULUS;

    printf("%lld\n", static_cast<long long>(emitted));
    printf("%lld\n", static_cast<long long>(next_code));
    printf("%lld\n", static_cast<long long>(checksum));
    return 0;
}
