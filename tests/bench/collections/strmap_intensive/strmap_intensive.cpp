// String-keyed HashMap stress workload — std::unordered_map<string, int>.
// Mirrors strmap_intensive.axle / strmap_intensive.rs (same LCG state,
// keyspace, insert / lookup counts, lookup walk).

#include <cstdint>
#include <cstdio>
#include <string>
#include <unordered_map>
#include <vector>

int main() {
    constexpr int inserts  = 50000;
    constexpr int lookups  = 500000;
    constexpr int keyspace = 20000;

    std::vector<std::string> pool;
    pool.reserve(keyspace);
    for (int i = 0; i < keyspace; ++i) {
        pool.emplace_back("key_" + std::to_string(i));
    }

    std::unordered_map<std::string, int32_t> m;
    m.reserve(16);

    int64_t seed = 12345;
    for (int i = 0; i < inserts; ++i) {
        seed = (seed * 48271) % 2147483647;
        int32_t key_idx = static_cast<int32_t>(seed % keyspace);
        int32_t value   = static_cast<int32_t>(seed % 100000);
        m[pool[key_idx]] = value;
    }

    int64_t sum = 0;
    int32_t hits = 0;
    for (int j = 0; j < lookups; ++j) {
        int32_t idx = j % keyspace;
        auto it = m.find(pool[idx]);
        if (it != m.end()) {
            ++hits;
            sum += it->second;
        }
    }

    std::printf("%d\n", static_cast<int32_t>(m.size()));
    std::printf("%d\n", hits);
    std::printf("%lld\n", static_cast<long long>(sum));
    return 0;
}
