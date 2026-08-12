// k-mer frequency counting on a synthetic 34 M-base DNA sequence.
// Equivalent to nucleotides.axle / nucleotides.cpp (same N, same LCG
// seed, same output format).
//
// Compile with:
//   rustc -C opt-level=3 -o nucleotides_rs_o3 nucleotides.rs

const N: usize = 34_000_000;

#[inline]
fn lcg(state: i32) -> i32 {
    state.wrapping_mul(1664525).wrapping_add(1013904223)
}

fn main() {
    let mut state: i32 = 12345;

    // DNA sequence — 34 M nucleotides as i32 (values 0..3).
    let mut seq: Vec<i32> = vec![0; N];
    for idx in 0..N {
        state = lcg(state);
        seq[idx] = (state >> 30) & 3;
    }

    // 1-mer (4 bins)
    let mut count1 = [0i32; 4];
    for idx in 0..N {
        count1[seq[idx] as usize] += 1;
    }

    // 2-mer (16 bins)
    let mut count2 = [0i32; 16];
    for idx in 0..N - 1 {
        let k = (seq[idx] * 4 + seq[idx + 1]) as usize;
        count2[k] += 1;
    }

    // 4-mer (256 bins)
    let mut count4 = vec![0i32; 256];
    for idx in 0..N - 3 {
        let k = (seq[idx] * 64 + seq[idx + 1] * 16 + seq[idx + 2] * 4 + seq[idx + 3]) as usize;
        count4[k] += 1;
    }

    // 6-mer (4096 bins, 16 KiB)
    let mut count6 = vec![0i32; 4096];
    for idx in 0..N - 5 {
        let k = (seq[idx] * 1024
            + seq[idx + 1] * 256
            + seq[idx + 2] * 64
            + seq[idx + 3] * 16
            + seq[idx + 4] * 4
            + seq[idx + 5]) as usize;
        count6[k] += 1;
    }

    // 8-mer (65536 bins, 256 KiB → L2)
    let mut count8 = vec![0i32; 65536];
    for idx in 0..N - 7 {
        let k = (seq[idx] * 16384
            + seq[idx + 1] * 4096
            + seq[idx + 2] * 1024
            + seq[idx + 3] * 256
            + seq[idx + 4] * 64
            + seq[idx + 5] * 16
            + seq[idx + 6] * 4
            + seq[idx + 7]) as usize;
        count8[k] += 1;
    }

    // Verification sums.
    let sum1: i32 = count1.iter().sum();
    let sum2: i32 = count2.iter().sum();
    let sum4: i32 = count4.iter().sum();
    let sum6: i32 = count6.iter().sum();
    let sum8: i32 = count8.iter().sum();

    println!("{}", sum1);
    println!("{}", sum2);
    println!("{}", sum4);
    println!("{}", sum6);
    println!("{}", sum8);
    println!("{}", count1[0]);
    println!("{}", count2[5]);
    println!("{}", count4[100]);
    println!("{}", count6[1000]);
    println!("{}", count8[12345]);
    println!("Done!");
}
