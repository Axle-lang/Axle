/* A* path queries and BFS flood fills on a 512 x 512 obstacle grid (27%
 * blocked, from an integer hash), integer algorithmics with array churn.
 * A*: 4-connected, unit step cost, Manhattan heuristic (admissible, so every
 * path is optimal), a binary min-heap hand-rolled on an i64 array with lazy
 * deletion (a stale entry is skipped when popped), keys packed as
 * f << 40 | h << 20 | node so a plain integer compare orders the queue and
 * breaks ties towards the node nearer the goal. Per-query scratch (g score,
 * open stamp, closed stamp) is reset by stamping with the query number, not
 * by clearing. The flood fills reuse a ring queue over the whole grid.
 * Stresses: heap sift loops, scattered loads and stores over 1 MB arrays,
 * 64-bit key packing, a ring-buffer queue, neighbour bounds tests.
 * One line: queries that reached the goal, total path length, total nodes
 * expanded, then flood-fill cells reached and the sum of their distances.
 * Equivalent to astar_grid.{axle,c,rs}.
 *
 * Compile with:
 *   clang++ -O3 -std=c++17 -ffp-contract=off -fno-math-errno -o astar_grid_cpp_o3 astar_grid.cpp
 */

#include <cstdint>
#include <cstdio>
#include <cstdlib>

#define W 512
#define H 512
#define CELLS 262144
#define QUERIES 400
#define FLOODS 130

typedef struct {
    int64_t *data;
    int32_t size;
} Heap;

static inline uint32_t hash32(uint32_t x) {
    uint32_t h = x;
    h = h ^ (h >> 16);
    h = h * 0x7feb352du;
    h = h ^ (h >> 15);
    h = h * 0x846ca68bu;
    h = h ^ (h >> 16);
    return h;
}

static inline void heap_push(Heap *hp, int64_t key) {
    int32_t i = hp->size;
    hp->size = i + 1;
    hp->data[i] = key;
    while (i > 0) {
        int32_t parent = (i - 1) / 2;
        if (hp->data[parent] <= hp->data[i]) {
            break;
        }
        int64_t t = hp->data[parent];
        hp->data[parent] = hp->data[i];
        hp->data[i] = t;
        i = parent;
    }
}

static inline int64_t heap_pop(Heap *hp) {
    int64_t top = hp->data[0];
    int32_t n = hp->size - 1;
    hp->size = n;
    if (n > 0) {
        hp->data[0] = hp->data[n];
        int32_t i = 0;
        for (;;) {
            int32_t l = 2 * i + 1;
            if (l >= n) {
                break;
            }
            int32_t smallest = l;
            if (l + 1 < n && hp->data[l + 1] < hp->data[l]) {
                smallest = l + 1;
            }
            if (hp->data[i] <= hp->data[smallest]) {
                break;
            }
            int64_t t = hp->data[i];
            hp->data[i] = hp->data[smallest];
            hp->data[smallest] = t;
            i = smallest;
        }
    }
    return top;
}

static inline int32_t iabs(int32_t v) {
    return v < 0 ? -v : v;
}

static inline int32_t manhattan(int32_t a, int32_t b) {
    return iabs((a & (W - 1)) - (b & (W - 1))) + iabs((a >> 9) - (b >> 9));
}

static int32_t pick_open(const uint8_t *blocked, uint32_t seed) {
    int32_t c = (int32_t)(hash32(seed) % (uint32_t)CELLS);
    while (blocked[c] != 0) {
        c = (c + 1) % CELLS;
    }
    return c;
}

int main(void) {
    uint8_t *blocked = (uint8_t *)calloc(CELLS, 1);
    for (int32_t i = 0; i < CELLS; ++i) {
        if (hash32((uint32_t)i + 0x7a000000u) % 100u < 27u) {
            blocked[i] = 1;
        }
    }
    int32_t *g = (int32_t *)calloc(CELLS, sizeof(int32_t));
    int32_t *open_stamp = (int32_t *)calloc(CELLS, sizeof(int32_t));
    int32_t *closed_stamp = (int32_t *)calloc(CELLS, sizeof(int32_t));
    Heap heap;
    heap.data = (int64_t *)calloc((size_t)CELLS * 4, sizeof(int64_t));
    heap.size = 0;
    int32_t dxs[4] = {1, -1, 0, 0};
    int32_t dys[4] = {0, 0, 1, -1};

    int64_t reached = 0;
    int64_t path_total = 0;
    int64_t expanded = 0;
    for (int32_t q = 1; q <= QUERIES; ++q) {
        int32_t start = pick_open(blocked, (uint32_t)q * 2u + 0xa0000000u);
        int32_t goal = pick_open(blocked, (uint32_t)q * 2u + 0xa0000001u);
        heap.size = 0;
        g[start] = 0;
        open_stamp[start] = q;
        int32_t h0 = manhattan(start, goal);
        heap_push(&heap, ((int64_t)h0 << 40) | ((int64_t)h0 << 20) | (int64_t)start);
        int32_t found = -1;
        while (heap.size > 0) {
            int64_t key = heap_pop(&heap);
            int32_t node = (int32_t)(key & 0xFFFFF);
            if (closed_stamp[node] == q) {
                continue;
            }
            closed_stamp[node] = q;
            expanded += 1;
            if (node == goal) {
                found = g[node];
                break;
            }
            int32_t nx = node & (W - 1);
            int32_t ny = node >> 9;
            for (int32_t d = 0; d < 4; ++d) {
                int32_t mx = nx + dxs[d];
                int32_t my = ny + dys[d];
                if (mx < 0 || mx >= W || my < 0 || my >= H) {
                    continue;
                }
                int32_t nb = (my << 9) | mx;
                if (blocked[nb] != 0) {
                    continue;
                }
                int32_t ng = g[node] + 1;
                if (open_stamp[nb] != q || ng < g[nb]) {
                    g[nb] = ng;
                    open_stamp[nb] = q;
                    int32_t hh = manhattan(nb, goal);
                    heap_push(&heap, ((int64_t)(ng + hh) << 40) | ((int64_t)hh << 20) | (int64_t)nb);
                }
            }
        }
        if (found >= 0) {
            reached += 1;
            path_total += found;
        }
    }

    /* BFS flood fills over a ring queue, distances in g, visited by stamp. */
    int32_t *ring = (int32_t *)calloc(CELLS, sizeof(int32_t));
    int64_t flood_cells = 0;
    int64_t flood_dist = 0;
    for (int32_t f = 1; f <= FLOODS; ++f) {
        int32_t stamp = QUERIES + f;
        int32_t src = pick_open(blocked, (uint32_t)f + 0xb0000000u);
        int32_t head = 0;
        int32_t tail = 0;
        int32_t count = 0;
        ring[tail] = src;
        tail = (tail + 1) & (CELLS - 1);
        count += 1;
        g[src] = 0;
        open_stamp[src] = stamp;
        while (count > 0) {
            int32_t node = ring[head];
            head = (head + 1) & (CELLS - 1);
            count -= 1;
            flood_cells += 1;
            flood_dist += g[node];
            int32_t nx = node & (W - 1);
            int32_t ny = node >> 9;
            for (int32_t d = 0; d < 4; ++d) {
                int32_t mx = nx + dxs[d];
                int32_t my = ny + dys[d];
                if (mx < 0 || mx >= W || my < 0 || my >= H) {
                    continue;
                }
                int32_t nb = (my << 9) | mx;
                if (blocked[nb] != 0 || open_stamp[nb] == stamp) {
                    continue;
                }
                open_stamp[nb] = stamp;
                g[nb] = g[node] + 1;
                ring[tail] = nb;
                tail = (tail + 1) & (CELLS - 1);
                count += 1;
            }
        }
    }
    printf("%lld %lld %lld %lld %lld\n", (long long)reached, (long long)path_total, (long long)expanded,
           (long long)flood_cells, (long long)flood_dist);
    free(blocked);
    free(g);
    free(open_stamp);
    free(closed_stamp);
    free(heap.data);
    free(ring);
    return 0;
}
