// Sort 2,000,000 i64 via a hand-written LSD radix sort — the same-algorithm
// baseline for sort_int.axle / sort_int.cpp. See sort_int.axle for the full
// bench description.

fn main() {
    let n: i64 = 2000000;
    let mut v: Vec<i64> = Vec::with_capacity(n as usize);
    let mut seed: i64 = 12345;
    for _ in 0..n {
        seed = (seed * 48271) % 2147483647;
        v.push(seed % 1000000);
    }

    // LSD radix sort, 8-bit digits. Every value is non-negative, so there
    // is no sign bit to flip: the max value tells us exactly which bytes
    // are significant, and any higher byte is zero for every element and
    // earns no pass.
    let mut max_val: i64 = 0;
    for &x in v.iter() {
        if x > max_val {
            max_val = x;
        }
    }

    let mut scratch: Vec<i64> = vec![0; n as usize];
    let mut src: &mut [i64] = &mut v;
    let mut dst: &mut [i64] = &mut scratch;
    for byte_idx in 0u32..8 {
        let shift = byte_idx * 8;
        if ((max_val as u64) >> shift) == 0 {
            break;
        }

        let mut count = [0i64; 256];
        for &x in src.iter() {
            let b = ((x >> shift) & 255) as usize;
            count[b] += 1;
        }
        let mut offset: i64 = 0;
        for c in count.iter_mut() {
            let cnt = *c;
            *c = offset;
            offset += cnt;
        }
        for &x in src.iter() {
            let b = ((x >> shift) & 255) as usize;
            dst[count[b] as usize] = x;
            count[b] += 1;
        }
        std::mem::swap(&mut src, &mut dst);
    }

    let mut sum: i64 = 0;
    for &x in src.iter() {
        sum += x;
    }
    println!("{}", sum);
    println!("{}", src[0]);
    println!("{}", src[(n / 2) as usize]);
    println!("{}", src[(n - 1) as usize]);
}
