// Word-frequency counting + top-K extraction — the tally at the bottom of
// every log analyser, search indexer and tf-idf pipeline.
//
// Phase 1 materialises a fixed vocabulary of V owned strings. Phase 2
// streams T tokens drawn from it by a deterministic LCG, skewed with
// `idx = u * u / V` for a Zipf-like distribution. Phase 3 extracts the top
// K by repeated max-scan over the first-seen index list.
//
// Fair-play notes — identical actions in all three languages: two map
// probes per token (read the count, write count+1) with the key stored
// only on first sight; each language uses its own stdlib hash container
// and therefore its own hasher; the top-K scan walks the first-seen list
// and breaks ties with a strict `>`.
//
// Equivalent to word_freq_topk.{axle,rs} — same V, T, K, same LCG, same
// probe count, same three printed lines.
//
// Compile with:
//   clang++ -O3 -std=c++17 -o word_freq_topk_cpp_o3 word_freq_topk.cpp

#include <cstdint>
#include <cstdio>
#include <string>
#include <unordered_map>
#include <vector>

constexpr int64_t V = 200000;
constexpr int64_t T = 3000000;
constexpr int64_t K = 10;

int main() {
    std::vector<std::string> words(static_cast<size_t>(V));
    for (int64_t p = 0; p < V; ++p) {
        words[static_cast<size_t>(p)] = std::to_string(p);
    }

    std::unordered_map<std::string, int64_t> counts;

    std::vector<int64_t> seen(static_cast<size_t>(V), 0);
    int64_t nseen = 0;

    int64_t seed = 12345;
    for (int64_t t = 0; t < T; ++t) {
        seed = (seed * 48271) % 2147483647;
        int64_t u = seed % V;
        int64_t idx = (u * u) / V;
        const std::string& w = words[static_cast<size_t>(idx)];

        // Probe 1 — read the current count.
        auto it = counts.find(w);
        int64_t c = (it == counts.end()) ? 0 : it->second;
        if (c == 0) {
            seen[static_cast<size_t>(nseen)] = idx;
            nseen += 1;
        }
        // Probe 2 — write count+1; copies the key only when absent.
        counts[w] = c + 1;
    }

    std::vector<unsigned char> taken(static_cast<size_t>(V), 0);
    int64_t top1 = 0;
    int64_t top_sum = 0;
    for (int64_t k = 0; k < K; ++k) {
        int64_t best_count = -1;
        int64_t best_idx = 0;
        for (int64_t i = 0; i < nseen; ++i) {
            int64_t vi = seen[static_cast<size_t>(i)];
            if (taken[static_cast<size_t>(vi)] == 0) {
                auto it = counts.find(words[static_cast<size_t>(vi)]);
                int64_t c = (it == counts.end()) ? 0 : it->second;
                if (c > best_count) {
                    best_count = c;
                    best_idx = vi;
                }
            }
        }
        taken[static_cast<size_t>(best_idx)] = 1;
        if (k == 0) {
            top1 = best_count;
        }
        top_sum += best_count;
    }

    printf("%lld\n", static_cast<long long>(counts.size()));
    printf("%lld\n", static_cast<long long>(top1));
    printf("%lld\n", static_cast<long long>(top_sum));
    return 0;
}
