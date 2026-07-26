// LRU cache simulation — the eviction policy in every page cache, CDN
// edge, ORM identity map and CPU-adjacent software cache.
//
// A hash map maps key → slot; recency order is an intrusive doubly-linked
// list over three parallel slot arrays (key, prev, next). A hit unlinks its
// slot and relinks it at the head; a miss on a full cache takes the tail
// slot, drops that key from the map, and reuses the slot.
//
// The access trace is a deterministic LCG skewed with `k = u * u / KS`, so
// a small set of hot keys dominates and the cache earns a real hit rate.
//
// Fair-play notes: same capacity, same trace, same list surgery, one map
// lookup per access plus one insert per miss and one erase per eviction in
// every language; each language uses its own stdlib hash map.
//
// Equivalent to lru_cache.{axle,rs} — same three printed lines (hits,
// misses, evictions).
//
// Compile with:
//   clang++ -O3 -std=c++17 -o lru_cache_cpp_o3 lru_cache.cpp

#include <cstdint>
#include <cstdio>
#include <unordered_map>
#include <vector>

constexpr int64_t CAP = 100000;
constexpr int64_t TRACE = 3000000;
constexpr int64_t KS = 400000;

int main() {
    std::vector<int64_t> slot_key(static_cast<size_t>(CAP), 0);
    std::vector<int32_t> prev(static_cast<size_t>(CAP), 0);
    std::vector<int32_t> next(static_cast<size_t>(CAP), 0);

    std::unordered_map<int64_t, int64_t> index;

    int64_t head = -1;
    int64_t tail = -1;
    int64_t used = 0;

    int64_t hits = 0;
    int64_t misses = 0;
    int64_t evictions = 0;

    int64_t seed = 20260726;
    for (int64_t t = 0; t < TRACE; ++t) {
        seed = (seed * 48271) % 2147483647;
        int64_t u = seed % KS;
        int64_t k = (u * u) / KS;

        auto it = index.find(k);
        int64_t s = (it == index.end()) ? -1 : it->second;
        bool relink = false;

        if (s >= 0) {
            hits += 1;
            relink = true;
        } else {
            misses += 1;
            if (used < CAP) {
                s = used;
                used += 1;
            } else {
                s = tail;
                evictions += 1;
                index.erase(slot_key[static_cast<size_t>(s)]);
                relink = true;
            }
            slot_key[static_cast<size_t>(s)] = k;
            index[k] = s;
        }

        if (relink) {
            int64_t p = prev[static_cast<size_t>(s)];
            int64_t n = next[static_cast<size_t>(s)];
            if (p >= 0) {
                next[static_cast<size_t>(p)] = static_cast<int32_t>(n);
            } else {
                head = n;
            }
            if (n >= 0) {
                prev[static_cast<size_t>(n)] = static_cast<int32_t>(p);
            } else {
                tail = p;
            }
        }

        prev[static_cast<size_t>(s)] = -1;
        next[static_cast<size_t>(s)] = static_cast<int32_t>(head);
        if (head >= 0) {
            prev[static_cast<size_t>(head)] = static_cast<int32_t>(s);
        }
        head = s;
        if (tail < 0) {
            tail = s;
        }
    }

    printf("%lld\n", static_cast<long long>(hits));
    printf("%lld\n", static_cast<long long>(misses));
    printf("%lld\n", static_cast<long long>(evictions));
    return 0;
}
