// Dijkstra's shortest paths over a weighted sparse digraph, with a binary
// min-heap built by hand on top of a vector — the routing kernel of every
// map, network planner and build scheduler.
//
// The graph is generated twice from the same LCG (pass 1 counts
// out-degrees, pass 2 scatters targets and weights into CSR arrays).
// Weights are 1..100.
//
// The priority queue is deliberately NOT `std::priority_queue`: the other
// languages would then be running different sift code. All three
// implement the same textbook binary heap — sift-up on push,
// swap-root-with-last then sift-down on pop — over their own growable list
// type. Stale entries are dropped lazily (`d > dist[node]` → skip). The
// heap entry packs distance above node id (`d * 2^20 + node`).
//
// The heap carries its own logical size and never shrinks the underlying
// list: a pop overwrites the root and drops the count, and a push reuses a
// retired slot before it appends. All three languages do exactly that — no
// language gets to call a tail-removal the others lack.
//
// Equivalent to dijkstra_heap.{axle,rs} — same graph, same heap, same
// lazy-skip rule, same two printed lines (settled count, summed distance).
//
// Compile with:
//   clang++ -O3 -std=c++17 -o dijkstra_heap_cpp_o3 dijkstra_heap.cpp

#include <cstdint>
#include <cstdio>
#include <vector>

constexpr int64_t N = 500000;
constexpr int64_t M = 3000000;
constexpr int64_t SHIFT = 1048576;
// `packed` is non-negative by construction (seed 0; every push is
// `nd * SHIFT + v` with `nd >= 1`, `v < 2^20`), so the unpack is an exact
// mask + arithmetic shift rather than a sign-corrected signed `%` and `/`.
constexpr int64_t SHIFT_BITS = 20;
constexpr int64_t SHIFT_MASK = SHIFT - 1;
constexpr int64_t INF = 1000000000000000000LL;

static void heap_push(std::vector<int64_t>& h, int64_t size, int64_t value) {
    if (size < static_cast<int64_t>(h.size())) {
        h[static_cast<size_t>(size)] = value;
    } else {
        h.push_back(value);
    }
    int64_t i = size;
    while (i > 0) {
        int64_t parent = (i - 1) / 2;
        int64_t pv = h[static_cast<size_t>(parent)];
        int64_t cv = h[static_cast<size_t>(i)];
        if (pv <= cv) {
            break;
        }
        h[static_cast<size_t>(parent)] = cv;
        h[static_cast<size_t>(i)] = pv;
        i = parent;
    }
}

static int64_t heap_pop(std::vector<int64_t>& h, int64_t size) {
    int64_t top = h[0];
    int64_t n = size - 1;
    int64_t last = h[static_cast<size_t>(n)];
    if (n > 0) {
        h[0] = last;
        int64_t i = 0;
        while (true) {
            int64_t l = 2 * i + 1;
            if (l >= n) {
                break;
            }
            int64_t smallest = l;
            int64_t r = l + 1;
            if (r < n && h[static_cast<size_t>(r)] < h[static_cast<size_t>(l)]) {
                smallest = r;
            }
            int64_t sv = h[static_cast<size_t>(smallest)];
            int64_t cv = h[static_cast<size_t>(i)];
            if (cv <= sv) {
                break;
            }
            h[static_cast<size_t>(i)] = sv;
            h[static_cast<size_t>(smallest)] = cv;
            i = smallest;
        }
    }
    return top;
}

int main() {
    std::vector<int32_t> off(static_cast<size_t>(N + 1), 0);
    int64_t seed = 24681357;
    for (int64_t e = 0; e < M; ++e) {
        seed = (seed * 48271) % 2147483647;
        int64_t u = seed % N;
        seed = (seed * 48271) % 2147483647;
        seed = (seed * 48271) % 2147483647;
        off[static_cast<size_t>(u + 1)] += 1;
    }
    for (int64_t i = 0; i < N; ++i) {
        off[static_cast<size_t>(i + 1)] += off[static_cast<size_t>(i)];
    }

    std::vector<int32_t> cursor(static_cast<size_t>(N), 0);
    std::vector<int32_t> adj(static_cast<size_t>(M), 0);
    std::vector<int32_t> wgt(static_cast<size_t>(M), 0);
    seed = 24681357;
    for (int64_t e = 0; e < M; ++e) {
        seed = (seed * 48271) % 2147483647;
        int64_t u = seed % N;
        seed = (seed * 48271) % 2147483647;
        int64_t v = seed % N;
        seed = (seed * 48271) % 2147483647;
        int64_t w = 1 + seed % 100;
        int64_t slot = static_cast<int64_t>(off[static_cast<size_t>(u)]) +
                       static_cast<int64_t>(cursor[static_cast<size_t>(u)]);
        adj[static_cast<size_t>(slot)] = static_cast<int32_t>(v);
        wgt[static_cast<size_t>(slot)] = static_cast<int32_t>(w);
        cursor[static_cast<size_t>(u)] += 1;
    }

    std::vector<int64_t> dist(static_cast<size_t>(N), INF);

    std::vector<int64_t> heap;
    int64_t hsize = 0;
    dist[0] = 0;
    heap_push(heap, hsize, 0);
    hsize += 1;

    int64_t settled = 0;
    while (hsize > 0) {
        int64_t packed = heap_pop(heap, hsize);
        hsize -= 1;
        int64_t node = packed & SHIFT_MASK;
        int64_t dcur = packed >> SHIFT_BITS;
        if (dcur > dist[static_cast<size_t>(node)]) {
            continue;
        }
        settled += 1;

        int64_t start = off[static_cast<size_t>(node)];
        int64_t end = off[static_cast<size_t>(node + 1)];
        for (int64_t k = start; k < end; ++k) {
            int64_t v = adj[static_cast<size_t>(k)];
            int64_t nd = dcur + static_cast<int64_t>(wgt[static_cast<size_t>(k)]);
            if (nd < dist[static_cast<size_t>(v)]) {
                dist[static_cast<size_t>(v)] = nd;
                heap_push(heap, hsize, nd * SHIFT + v);
                hsize += 1;
            }
        }
    }

    int64_t total = 0;
    for (int64_t n = 0; n < N; ++n) {
        if (dist[static_cast<size_t>(n)] < INF) {
            total += dist[static_cast<size_t>(n)];
        }
    }

    printf("%lld\n", static_cast<long long>(settled));
    printf("%lld\n", static_cast<long long>(total));
    return 0;
}
