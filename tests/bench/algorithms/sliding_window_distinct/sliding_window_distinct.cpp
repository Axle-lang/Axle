// Longest window containing at most K distinct symbols — the two-pointer
// + multiset-count pattern behind rate limiters, session windows, and the
// "longest substring with at most K distinct characters" family.
//
// A hash map holds the live count of every symbol inside the window. The
// right edge always advances; when the distinct count exceeds K the left
// edge advances, decrementing counts and erasing the entry that reaches
// zero — so the loop exercises the insert, update AND delete paths, which
// insert-only benchmarks never do.
//
// The stream is a deterministic LCG over a 4096-symbol alphabet.
//
// Fair-play notes: same stream, same K, same pointer discipline, same
// per-step probe counts, each language on its own stdlib hash map.
//
// Equivalent to sliding_window_distinct.{axle,rs} — same three printed
// lines (best window length, its start, erased-entry count).
//
// Compile with:
//   clang++ -O3 -std=c++17 -o sliding_window_cpp_o3 sliding_window_distinct.cpp

#include <cstdint>
#include <cstdio>
#include <unordered_map>
#include <vector>

constexpr int64_t T = 5000000;
constexpr int64_t ALPHA = 4096;
constexpr int64_t K = 1000;

int main() {
    std::vector<int32_t> data(static_cast<size_t>(T), 0);
    int64_t seed = 31415927;
    for (int64_t i = 0; i < T; ++i) {
        seed = (seed * 48271) % 2147483647;
        data[static_cast<size_t>(i)] = static_cast<int32_t>(seed % ALPHA);
    }

    std::unordered_map<int64_t, int64_t> counts;
    int64_t distinct = 0;
    int64_t removals = 0;

    int64_t best_len = 0;
    int64_t best_start = 0;
    int64_t left = 0;

    for (int64_t right = 0; right < T; ++right) {
        int64_t s = data[static_cast<size_t>(right)];
        auto it = counts.find(s);
        int64_t c = (it == counts.end()) ? 0 : it->second;
        if (c == 0) {
            distinct += 1;
        }
        counts[s] = c + 1;

        while (distinct > K) {
            int64_t ls = data[static_cast<size_t>(left)];
            auto lit = counts.find(ls);
            int64_t lc = (lit == counts.end()) ? 0 : lit->second;
            if (lc == 1) {
                counts.erase(ls);
                distinct -= 1;
                removals += 1;
            } else {
                counts[ls] = lc - 1;
            }
            left += 1;
        }

        int64_t len = right - left + 1;
        if (len > best_len) {
            best_len = len;
            best_start = left;
        }
    }

    printf("%lld\n", static_cast<long long>(best_len));
    printf("%lld\n", static_cast<long long>(best_start));
    printf("%lld\n", static_cast<long long>(removals));
    return 0;
}
