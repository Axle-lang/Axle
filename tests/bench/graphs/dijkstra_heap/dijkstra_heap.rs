// Dijkstra's shortest paths over a weighted sparse digraph, with a binary
// min-heap built by hand on top of a Vec — the routing kernel of every
// map, network planner and build scheduler.
//
// The graph is generated twice from the same LCG (pass 1 counts
// out-degrees, pass 2 scatters targets and weights into CSR arrays).
// Weights are 1..100.
//
// The priority queue is deliberately NOT `BinaryHeap`: the other languages
// would then be running different sift code. All three implement the same
// textbook binary heap — sift-up on push, swap-root-with-last then
// sift-down on pop — over their own growable list type. Stale entries are
// dropped lazily (`d > dist[node]` → skip). The heap entry packs distance
// above node id (`d * 2^20 + node`).
//
// The heap carries its own logical size and never shrinks the underlying
// list: a pop overwrites the root and drops the count, and a push reuses a
// retired slot before it appends. All three languages do exactly that — no
// language gets to call a tail-removal the others lack.
//
// Equivalent to dijkstra_heap.{axle,cpp} — same graph, same heap, same
// lazy-skip rule, same two printed lines (settled count, summed distance).
//
// Compile with:
//   rustc -C opt-level=3 -o dijkstra_heap_rs_o3 dijkstra_heap.rs

const N: i64 = 500000;
const M: i64 = 3000000;
const SHIFT: i64 = 1048576;
// `packed` is non-negative by construction (seed 0; every push is
// `nd * SHIFT + v` with `nd >= 1`, `v < 2^20`), so the unpack is an exact
// mask + arithmetic shift rather than a sign-corrected signed `%` and `/`.
const SHIFT_BITS: u32 = 20;
const SHIFT_MASK: i64 = SHIFT - 1;
const INF: i64 = 1000000000000000000;

fn heap_push(h: &mut Vec<i64>, size: i64, value: i64) {
    if size < h.len() as i64 {
        h[size as usize] = value;
    } else {
        h.push(value);
    }
    let mut i = size;
    while i > 0 {
        let parent = (i - 1) / 2;
        let pv = h[parent as usize];
        let cv = h[i as usize];
        if pv <= cv {
            break;
        }
        h[parent as usize] = cv;
        h[i as usize] = pv;
        i = parent;
    }
}

fn heap_pop(h: &mut Vec<i64>, size: i64) -> i64 {
    let top = h[0];
    let n = size - 1;
    let last = h[n as usize];
    if n > 0 {
        h[0] = last;
        let mut i: i64 = 0;
        loop {
            let l = 2 * i + 1;
            if l >= n {
                break;
            }
            let mut smallest = l;
            let r = l + 1;
            if r < n && h[r as usize] < h[l as usize] {
                smallest = r;
            }
            let sv = h[smallest as usize];
            let cv = h[i as usize];
            if cv <= sv {
                break;
            }
            h[i as usize] = sv;
            h[smallest as usize] = cv;
            i = smallest;
        }
    }
    top
}

fn main() {
    let mut off: Vec<i32> = vec![0i32; (N + 1) as usize];
    let mut seed: i64 = 24681357;
    let mut e: i64 = 0;
    while e < M {
        seed = (seed * 48271) % 2147483647;
        let u = seed % N;
        seed = (seed * 48271) % 2147483647;
        seed = (seed * 48271) % 2147483647;
        off[(u + 1) as usize] += 1;
        e += 1;
    }
    let mut i: i64 = 0;
    while i < N {
        off[(i + 1) as usize] += off[i as usize];
        i += 1;
    }

    let mut cursor: Vec<i32> = vec![0i32; N as usize];
    let mut adj: Vec<i32> = vec![0i32; M as usize];
    let mut wgt: Vec<i32> = vec![0i32; M as usize];
    seed = 24681357;
    e = 0;
    while e < M {
        seed = (seed * 48271) % 2147483647;
        let u = seed % N;
        seed = (seed * 48271) % 2147483647;
        let v = seed % N;
        seed = (seed * 48271) % 2147483647;
        let w = 1 + seed % 100;
        let slot = off[u as usize] as i64 + cursor[u as usize] as i64;
        adj[slot as usize] = v as i32;
        wgt[slot as usize] = w as i32;
        cursor[u as usize] += 1;
        e += 1;
    }

    let mut dist: Vec<i64> = vec![INF; N as usize];

    let mut heap: Vec<i64> = Vec::new();
    let mut hsize: i64 = 0;
    dist[0] = 0;
    heap_push(&mut heap, hsize, 0);
    hsize += 1;

    let mut settled: i64 = 0;
    while hsize > 0 {
        let packed = heap_pop(&mut heap, hsize);
        hsize -= 1;
        let node = packed & SHIFT_MASK;
        let dcur = packed >> SHIFT_BITS;
        if dcur > dist[node as usize] {
            continue;
        }
        settled += 1;

        let start = off[node as usize] as i64;
        let end = off[(node + 1) as usize] as i64;
        let mut k = start;
        while k < end {
            let v = adj[k as usize] as i64;
            let nd = dcur + wgt[k as usize] as i64;
            if nd < dist[v as usize] {
                dist[v as usize] = nd;
                heap_push(&mut heap, hsize, nd * SHIFT + v);
                hsize += 1;
            }
            k += 1;
        }
    }

    let mut total: i64 = 0;
    let mut n: i64 = 0;
    while n < N {
        if dist[n as usize] < INF {
            total += dist[n as usize];
        }
        n += 1;
    }

    println!("{}", settled);
    println!("{}", total);
}
