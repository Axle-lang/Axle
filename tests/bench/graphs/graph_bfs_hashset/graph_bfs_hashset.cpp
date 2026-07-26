// Breadth-first search over a large sparse digraph, frontier in a vector
// and visited set in a hash set — the reachability query behind dependency
// resolvers, crawlers and "who can see this" checks.
//
// The graph is generated twice from the same LCG (pass 1 counts
// out-degrees, pass 2 scatters targets into a CSR array) so no edge-pair
// list is ever materialised. The BFS packs the depth into the queue entry
// (`depth * 2^20 + node`), so the hash set is the only visited
// bookkeeping and each discovered neighbour costs exactly two set probes.
//
// Fair-play notes: same N, same M, same LCG and edge order, same CSR
// layout, same two-probe discovery, and each language uses its own stdlib
// hash set — the hasher is part of what is compared.
//
// Equivalent to graph_bfs_hashset.{axle,rs} — same graph, same traversal
// order, same two printed lines (reachable count, summed depth).
//
// Compile with:
//   clang++ -O3 -std=c++17 -o graph_bfs_cpp_o3 graph_bfs_hashset.cpp

#include <cstdint>
#include <cstdio>
#include <unordered_set>
#include <vector>

constexpr int64_t N = 1000000;
constexpr int64_t M = 3000000;
constexpr int64_t SHIFT = 1048576;

int main() {
    std::vector<int32_t> off(static_cast<size_t>(N + 1), 0);

    int64_t seed = 987654321;
    for (int64_t e = 0; e < M; ++e) {
        seed = (seed * 48271) % 2147483647;
        int64_t u = seed % N;
        seed = (seed * 48271) % 2147483647;
        off[static_cast<size_t>(u + 1)] += 1;
    }

    for (int64_t i = 0; i < N; ++i) {
        off[static_cast<size_t>(i + 1)] += off[static_cast<size_t>(i)];
    }

    std::vector<int32_t> cursor(static_cast<size_t>(N), 0);
    std::vector<int32_t> adj(static_cast<size_t>(M), 0);
    seed = 987654321;
    for (int64_t e = 0; e < M; ++e) {
        seed = (seed * 48271) % 2147483647;
        int64_t u = seed % N;
        seed = (seed * 48271) % 2147483647;
        int64_t v = seed % N;
        int64_t slot = static_cast<int64_t>(off[static_cast<size_t>(u)]) +
                       static_cast<int64_t>(cursor[static_cast<size_t>(u)]);
        adj[static_cast<size_t>(slot)] = static_cast<int32_t>(v);
        cursor[static_cast<size_t>(u)] += 1;
    }

    std::unordered_set<int64_t> visited;
    std::vector<int64_t> queue;
    visited.insert(0);
    queue.push_back(0);

    int64_t depth_sum = 0;
    int64_t head = 0;
    while (head < static_cast<int64_t>(queue.size())) {
        int64_t packed = queue[static_cast<size_t>(head)];
        head += 1;
        int64_t node = packed % SHIFT;
        int64_t depth = packed / SHIFT;
        depth_sum += depth;

        int64_t start = off[static_cast<size_t>(node)];
        int64_t end = off[static_cast<size_t>(node + 1)];
        for (int64_t k = start; k < end; ++k) {
            int64_t nb = adj[static_cast<size_t>(k)];
            if (visited.find(nb) == visited.end()) {
                visited.insert(nb);
                queue.push_back((depth + 1) * SHIFT + nb);
            }
        }
    }

    printf("%lld\n", static_cast<long long>(visited.size()));
    printf("%lld\n", static_cast<long long>(depth_sum));
    return 0;
}
