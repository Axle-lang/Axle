// Multi-pattern Rabin–Karp search — one rolling hash over the text against
// a hash set of pattern fingerprints. This is how rsync finds matching
// blocks, how plagiarism and near-duplicate detectors shingle documents,
// and how a scanner screens thousands of signatures in a single pass.
//
// A polynomial hash `h = (h * BASE + symbol) mod P` over a W-symbol window
// is rolled across the text: the outgoing symbol is subtracted (scaled by
// BASE^(W-1)) and the incoming one folded in, then the fingerprint is
// probed against the set — one modular update plus one probe per position.
// The patterns are windows sampled out of the text itself, so every one is
// guaranteed to be found.
//
// Fair-play notes: same text, same patterns, same hash constants, same
// probe per position, each language on its own stdlib hash set.
//
// Equivalent to rabin_karp_multi.{axle,rs} — same two printed lines
// (distinct fingerprints, matching positions).
//
// Compile with:
//   clang++ -O3 -std=c++17 -o rabin_karp_cpp_o3 rabin_karp_multi.cpp

#include <cstdint>
#include <cstdio>
#include <unordered_set>
#include <vector>

constexpr int64_t L = 8000000;
constexpr int64_t W = 16;
constexpr int64_t PATTERNS = 20000;
constexpr int64_t BASE = 257;
constexpr int64_t P = 1000000007;

int main() {
    std::vector<int32_t> text(static_cast<size_t>(L), 0);
    int64_t seed = 8675309;
    for (int64_t i = 0; i < L; ++i) {
        seed = (seed * 48271) % 2147483647;
        text[static_cast<size_t>(i)] = static_cast<int32_t>(seed % 256);
    }

    int64_t power = 1;
    for (int64_t e = 0; e < W - 1; ++e) {
        power = (power * BASE) % P;
    }

    std::unordered_set<int64_t> patterns;
    int64_t pseed = 1234567;
    for (int64_t p = 0; p < PATTERNS; ++p) {
        pseed = (pseed * 48271) % 2147483647;
        int64_t start = pseed % (L - W);
        int64_t h = 0;
        for (int64_t k = 0; k < W; ++k) {
            h = (h * BASE + static_cast<int64_t>(text[static_cast<size_t>(start + k)])) % P;
        }
        patterns.insert(h);
    }

    int64_t hash = 0;
    for (int64_t j = 0; j < W; ++j) {
        hash = (hash * BASE + static_cast<int64_t>(text[static_cast<size_t>(j)])) % P;
    }

    int64_t hits = 0;
    if (patterns.find(hash) != patterns.end()) {
        hits += 1;
    }

    for (int64_t pos = W; pos < L; ++pos) {
        int64_t out = text[static_cast<size_t>(pos - W)];
        hash = (hash - out * power % P + P) % P;
        hash = (hash * BASE + static_cast<int64_t>(text[static_cast<size_t>(pos)])) % P;
        if (patterns.find(hash) != patterns.end()) {
            hits += 1;
        }
    }

    printf("%lld\n", static_cast<long long>(patterns.size()));
    printf("%lld\n", static_cast<long long>(hits));
    return 0;
}
