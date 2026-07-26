// Deduplication + Jaccard similarity of two large id streams — the shape
// of near-duplicate detection, audience overlap, and "which shingles do
// these two documents share".
//
// Two deterministic LCG streams are deduplicated into hash sets (most adds
// are rejected repeats). The intersection is counted by replaying stream B
// and probing set A, with a `counted` set making "each distinct element
// once" precise without iterating a set — Axle cannot walk a set, so all
// three languages probe from the source stream.
//
// Fair-play notes: same streams, same probe order, same probe counts, each
// language using its own stdlib hash set.
//
// Equivalent to set_jaccard.{axle,rs} — same four printed lines (|A|, |B|,
// |A ∩ B|, |A ∪ B|).
//
// Compile with:
//   clang++ -O3 -std=c++17 -o set_jaccard_cpp_o3 set_jaccard.cpp

#include <cstdint>
#include <cstdio>
#include <unordered_set>

constexpr int64_t NA = 3000000;
constexpr int64_t NB = 3000000;
constexpr int64_t SPACE_A = 1500000;
constexpr int64_t SPACE_B = 1500000;
constexpr int64_t OFFSET = 750000;

int main() {
    std::unordered_set<int64_t> a;
    int64_t seed = 11111;
    for (int64_t i = 0; i < NA; ++i) {
        seed = (seed * 48271) % 2147483647;
        a.insert(seed % SPACE_A);
    }

    std::unordered_set<int64_t> b;
    int64_t seed_b = 22222;
    for (int64_t j = 0; j < NB; ++j) {
        seed_b = (seed_b * 48271) % 2147483647;
        b.insert(OFFSET + seed_b % SPACE_B);
    }

    std::unordered_set<int64_t> counted;
    int64_t overlap = 0;
    seed_b = 22222;
    for (int64_t k = 0; k < NB; ++k) {
        seed_b = (seed_b * 48271) % 2147483647;
        int64_t v = OFFSET + seed_b % SPACE_B;
        if (a.find(v) != a.end() && counted.find(v) == counted.end()) {
            counted.insert(v);
            overlap += 1;
        }
    }

    int64_t union_size =
        static_cast<int64_t>(a.size()) + static_cast<int64_t>(b.size()) - overlap;

    printf("%lld\n", static_cast<long long>(a.size()));
    printf("%lld\n", static_cast<long long>(b.size()));
    printf("%lld\n", static_cast<long long>(overlap));
    printf("%lld\n", static_cast<long long>(union_size));
    return 0;
}
