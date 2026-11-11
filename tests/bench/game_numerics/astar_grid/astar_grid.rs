// A* path queries and BFS flood fills on a 512 x 512 obstacle grid (27%
// blocked, from an integer hash), integer algorithmics with array churn.
// A*: 4-connected, unit step cost, Manhattan heuristic (admissible, so every
// path is optimal), a binary min-heap hand-rolled on an i64 array with lazy
// deletion (a stale entry is skipped when popped), keys packed as
// f << 40 | h << 20 | node so a plain integer compare orders the queue and
// breaks ties towards the node nearer the goal. Per-query scratch (g score,
// open stamp, closed stamp) is reset by stamping with the query number, not
// by clearing. The flood fills reuse a ring queue over the whole grid.
// Stresses: heap sift loops, scattered loads and stores over 1 MB arrays,
// 64-bit key packing, a ring-buffer queue, neighbour bounds tests.
// One line: queries that reached the goal, total path length, total nodes
// expanded, then flood-fill cells reached and the sum of their distances.
// Equivalent to astar_grid.{axle,c,cpp}.
//
// Compile with:
//   rustc -C opt-level=3 -o astar_grid_rs_o3 astar_grid.rs

const W: i32 = 512;
const H: i32 = 512;
const CELLS: i32 = 262144;
const QUERIES: i32 = 400;
const FLOODS: i32 = 130;

struct Heap {
    data: Vec<i64>,
    size: i32,
}

impl Heap {
    fn new(capacity: usize) -> Heap {
        Heap { data: vec![0; capacity], size: 0 }
    }

    #[inline]
    fn clear(&mut self) {
        self.size = 0;
    }

    #[inline]
    fn is_empty(&self) -> bool {
        self.size == 0
    }

    #[inline]
    fn push(&mut self, key: i64) {
        let mut i = self.size;
        self.size = i + 1;
        self.data[i as usize] = key;
        while i > 0 {
            let parent = (i - 1) / 2;
            if self.data[parent as usize] <= self.data[i as usize] {
                break;
            }
            let t = self.data[parent as usize];
            self.data[parent as usize] = self.data[i as usize];
            self.data[i as usize] = t;
            i = parent;
        }
    }

    #[inline]
    fn pop(&mut self) -> i64 {
        let top = self.data[0];
        let n = self.size - 1;
        self.size = n;
        if n > 0 {
            self.data[0] = self.data[n as usize];
            let mut i: i32 = 0;
            loop {
                let l = 2 * i + 1;
                if l >= n {
                    break;
                }
                let mut smallest = l;
                if l + 1 < n && self.data[(l + 1) as usize] < self.data[l as usize] {
                    smallest = l + 1;
                }
                if self.data[i as usize] <= self.data[smallest as usize] {
                    break;
                }
                let t = self.data[i as usize];
                self.data[i as usize] = self.data[smallest as usize];
                self.data[smallest as usize] = t;
                i = smallest;
            }
        }
        top
    }
}

#[inline]
fn hash32(x: u32) -> u32 {
    let mut h = x;
    h = h ^ (h >> 16);
    h = h.wrapping_mul(0x7feb352d);
    h = h ^ (h >> 15);
    h = h.wrapping_mul(0x846ca68b);
    h = h ^ (h >> 16);
    h
}

#[inline]
fn iabs(v: i32) -> i32 {
    if v < 0 { -v } else { v }
}

#[inline]
fn manhattan(a: i32, b: i32) -> i32 {
    iabs((a & (W - 1)) - (b & (W - 1))) + iabs((a >> 9) - (b >> 9))
}

fn pick_open(blocked: &[u8], seed: u32) -> i32 {
    let mut c = (hash32(seed) % (CELLS as u32)) as i32;
    while blocked[c as usize] != 0 {
        c = (c + 1) % CELLS;
    }
    c
}

fn main() {
    let mut blocked: Vec<u8> = vec![0; CELLS as usize];
    for i in 0..CELLS {
        if hash32((i as u32).wrapping_add(0x7a000000)) % 100 < 27 {
            blocked[i as usize] = 1;
        }
    }
    let mut g: Vec<i32> = vec![0; CELLS as usize];
    let mut open_stamp: Vec<i32> = vec![0; CELLS as usize];
    let mut closed_stamp: Vec<i32> = vec![0; CELLS as usize];
    let mut heap = Heap::new(1048576);
    let dxs: [i32; 4] = [1, -1, 0, 0];
    let dys: [i32; 4] = [0, 0, 1, -1];

    let mut reached: i64 = 0;
    let mut path_total: i64 = 0;
    let mut expanded: i64 = 0;
    for q in 1..=QUERIES {
        let start = pick_open(&blocked, (q as u32) * 2 + 0xa0000000);
        let goal = pick_open(&blocked, (q as u32) * 2 + 0xa0000001);
        heap.clear();
        g[start as usize] = 0;
        open_stamp[start as usize] = q;
        let h0 = manhattan(start, goal);
        heap.push(((h0 as i64) << 40) | ((h0 as i64) << 20) | (start as i64));
        let mut found: i32 = -1;
        while !heap.is_empty() {
            let key = heap.pop();
            let node = (key & 0xFFFFF) as i32;
            if closed_stamp[node as usize] == q {
                continue;
            }
            closed_stamp[node as usize] = q;
            expanded += 1;
            if node == goal {
                found = g[node as usize];
                break;
            }
            let nx = node & (W - 1);
            let ny = node >> 9;
            for d in 0..4usize {
                let mx = nx + dxs[d];
                let my = ny + dys[d];
                if mx < 0 || mx >= W || my < 0 || my >= H {
                    continue;
                }
                let nb = (my << 9) | mx;
                if blocked[nb as usize] != 0 {
                    continue;
                }
                let ng = g[node as usize] + 1;
                if open_stamp[nb as usize] != q || ng < g[nb as usize] {
                    g[nb as usize] = ng;
                    open_stamp[nb as usize] = q;
                    let hh = manhattan(nb, goal);
                    heap.push((((ng + hh) as i64) << 40) | ((hh as i64) << 20) | (nb as i64));
                }
            }
        }
        if found >= 0 {
            reached += 1;
            path_total += found as i64;
        }
    }

    // BFS flood fills over a ring queue, distances in g, visited by stamp.
    let mut ring: Vec<i32> = vec![0; CELLS as usize];
    let mut flood_cells: i64 = 0;
    let mut flood_dist: i64 = 0;
    for f in 1..=FLOODS {
        let stamp = QUERIES + f;
        let src = pick_open(&blocked, (f as u32) + 0xb0000000);
        let mut head: i32 = 0;
        let mut tail: i32 = 0;
        let mut count: i32 = 0;
        ring[tail as usize] = src;
        tail = (tail + 1) & (CELLS - 1);
        count += 1;
        g[src as usize] = 0;
        open_stamp[src as usize] = stamp;
        while count > 0 {
            let node = ring[head as usize];
            head = (head + 1) & (CELLS - 1);
            count -= 1;
            flood_cells += 1;
            flood_dist += g[node as usize] as i64;
            let nx = node & (W - 1);
            let ny = node >> 9;
            for d in 0..4usize {
                let mx = nx + dxs[d];
                let my = ny + dys[d];
                if mx < 0 || mx >= W || my < 0 || my >= H {
                    continue;
                }
                let nb = (my << 9) | mx;
                if blocked[nb as usize] != 0 || open_stamp[nb as usize] == stamp {
                    continue;
                }
                open_stamp[nb as usize] = stamp;
                g[nb as usize] = g[node as usize] + 1;
                ring[tail as usize] = nb;
                tail = (tail + 1) & (CELLS - 1);
                count += 1;
            }
        }
    }
    println!("{} {} {} {} {}", reached, path_total, expanded, flood_cells, flood_dist);
}
