// Breadth-first search over a large sparse digraph, frontier in a Vec and
// visited set in a HashSet — the reachability query behind dependency
// resolvers, crawlers and "who can see this" checks.
//
// The graph is generated twice from the same LCG (pass 1 counts
// out-degrees, pass 2 scatters targets into a CSR array) so no edge-pair
// list is ever materialised. The BFS packs the depth into the queue entry
// (`depth * 2^20 + node`), so the HashSet is the only visited bookkeeping
// and each discovered neighbour costs exactly two set probes.
//
// Fair-play notes: same N, same M, same LCG and edge order, same CSR
// layout, same two-probe discovery, and each language uses its own stdlib
// hash set (Rust's default SipHash here) — the hasher is part of what is
// compared.
//
// Equivalent to graph_bfs_hashset.{axle,cpp} — same graph, same traversal
// order, same two printed lines (reachable count, summed depth).
//
// Compile with:
//   rustc -C opt-level=3 -o graph_bfs_rs_o3 graph_bfs_hashset.rs

use std::collections::HashSet;

const N: i64 = 1000000;
const M: i64 = 3000000;
const SHIFT: i64 = 1048576;

fn main() {
    let mut off: Vec<i32> = vec![0i32; (N + 1) as usize];

    let mut seed: i64 = 987654321;
    let mut e: i64 = 0;
    while e < M {
        seed = (seed * 48271) % 2147483647;
        let u = seed % N;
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
    seed = 987654321;
    e = 0;
    while e < M {
        seed = (seed * 48271) % 2147483647;
        let u = seed % N;
        seed = (seed * 48271) % 2147483647;
        let v = seed % N;
        let slot = off[u as usize] as i64 + cursor[u as usize] as i64;
        adj[slot as usize] = v as i32;
        cursor[u as usize] += 1;
        e += 1;
    }

    let mut visited: HashSet<i64> = HashSet::new();
    let mut queue: Vec<i64> = Vec::new();
    visited.insert(0);
    queue.push(0);

    let mut depth_sum: i64 = 0;
    let mut head: i64 = 0;
    while head < queue.len() as i64 {
        let packed = queue[head as usize];
        head += 1;
        let node = packed % SHIFT;
        let depth = packed / SHIFT;
        depth_sum += depth;

        let start = off[node as usize] as i64;
        let end = off[(node + 1) as usize] as i64;
        let mut k = start;
        while k < end {
            let nb = adj[k as usize] as i64;
            if !visited.contains(&nb) {
                visited.insert(nb);
                queue.push((depth + 1) * SHIFT + nb);
            }
            k += 1;
        }
    }

    println!("{}", visited.len() as i64);
    println!("{}", depth_sum);
}
