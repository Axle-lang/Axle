// String-hasher throughput benchmark — C++ reference.
//
// A hand-rolled open-addressing hash map mirroring the Axle `StrMap` and
// the Rust sibling: linear probing, cached hashes, a 0.75 load factor and
// ×2 growth. Each language uses its own native string hasher — here
// `std::hash<std::string>`. The three siblings measure the hasher + probe
// loop over an identical layout, not one language's stdlib container
// against another's.
//
// The three printed lines (size, hits, checksum) are byte-identical to
// the Axle and Rust siblings — they depend only on which keys/values were
// stored, never on a hasher's probe order.
//
// Compile with:
//   clang++ -O3 -std=c++17 -o strmap_intensive_cpp strmap_intensive.cpp

#include <cstdint>
#include <cstdio>
#include <functional>
#include <string>
#include <vector>

struct StrMap {
    std::vector<std::string> keys;
    std::vector<int32_t> values;
    std::vector<uint64_t> hashes;
    std::vector<uint8_t> states; // 0 = empty, 1 = occupied
    int32_t cap, len, mask;
    std::hash<std::string> hasher;

    explicit StrMap(int32_t initial_cap) {
        int32_t c = initial_cap < 4 ? 4 : initial_cap;
        int32_t p = 1;
        while (p < c) p *= 2;
        cap = p;
        mask = p - 1;
        len = 0;
        keys.resize(p);
        values.assign(p, 0);
        hashes.assign(p, 0);
        states.assign(p, 0);
    }

    void insert_cached(std::string key, int32_t value, uint64_t h) {
        int32_t i = static_cast<int32_t>(h) & mask;
        for (;;) {
            if (states[i] == 0) {
                keys[i] = std::move(key);
                values[i] = value;
                hashes[i] = h;
                states[i] = 1;
                ++len;
                return;
            }
            i = (i + 1) & mask;
        }
    }

    void rehash(int32_t new_cap) {
        auto old_keys = std::move(keys);
        auto old_values = std::move(values);
        auto old_hashes = std::move(hashes);
        auto old_states = std::move(states);
        int32_t old_cap = cap;
        cap = new_cap;
        mask = new_cap - 1;
        len = 0;
        keys.assign(new_cap, std::string());
        values.assign(new_cap, 0);
        hashes.assign(new_cap, 0);
        states.assign(new_cap, 0);
        for (int32_t r = 0; r < old_cap; ++r) {
            if (old_states[r] == 1) {
                insert_cached(std::move(old_keys[r]), old_values[r], old_hashes[r]);
            }
        }
    }

    void put(const std::string& key, int32_t value) {
        if (len * 4 >= cap * 3) rehash(cap * 2);
        uint64_t h = hasher(key);
        int32_t i = static_cast<int32_t>(h) & mask;
        for (;;) {
            if (states[i] == 0) {
                keys[i] = key;
                values[i] = value;
                hashes[i] = h;
                states[i] = 1;
                ++len;
                return;
            }
            if (hashes[i] == h && keys[i] == key) {
                values[i] = value;
                return;
            }
            i = (i + 1) & mask;
        }
    }

    bool get(const std::string& key, int32_t& out) const {
        uint64_t h = hasher(key);
        int32_t i = static_cast<int32_t>(h) & mask;
        int32_t probed = 0;
        while (probed < cap) {
            if (states[i] == 0) return false;
            if (hashes[i] == h && keys[i] == key) {
                out = values[i];
                return true;
            }
            i = (i + 1) & mask;
            ++probed;
        }
        return false;
    }
};

int main() {
    constexpr int inserts = 50000;
    constexpr int lookups = 500000;
    constexpr int keyspace = 20000;

    std::vector<std::string> pool;
    pool.reserve(keyspace);
    for (int i = 0; i < keyspace; ++i) {
        pool.emplace_back("key_" + std::to_string(i));
    }

    StrMap m(16);

    int64_t seed = 12345;
    for (int i = 0; i < inserts; ++i) {
        seed = (seed * 48271) % 2147483647;
        int32_t key_idx = static_cast<int32_t>(seed % keyspace);
        int32_t value = static_cast<int32_t>(seed % 100000);
        m.put(pool[key_idx], value);
    }

    int64_t sum = 0;
    int32_t hits = 0;
    int32_t v = 0;
    for (int j = 0; j < lookups; ++j) {
        int32_t idx = j % keyspace;
        if (m.get(pool[idx], v)) {
            ++hits;
            sum += v;
        }
    }

    std::printf("%d\n", m.len);
    std::printf("%d\n", hits);
    std::printf("%lld\n", static_cast<long long>(sum));
    return 0;
}
