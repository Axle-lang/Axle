// Mandelbrot set on a 3600 × 3600 grid, max 50 iterations.
// Equivalent to mandelbrot.axle / mandelbrot.cpp.

const W: usize = 3600;
const H: usize = 3600;
const MAX_ITER: i32 = 50;

fn main() {
    let mut iters: Vec<i32> = vec![0; W * H];

    // Render — per-pixel z² + c escape iteration.
    for y in 0..H {
        let cy: f64 = -2.0 + 4.0 * (y as f64) / 3600.0;
        for x in 0..W {
            let cx: f64 = -2.0 + 4.0 * (x as f64) / 3600.0;
            let mut zx: f64 = 0.0;
            let mut zy: f64 = 0.0;
            let mut n: i32 = 0;
            let mut escaped: bool = false;
            for _iter in 0..MAX_ITER {
                if !escaped {
                    let zx2 = zx * zx;
                    let zy2 = zy * zy;
                    if zx2 + zy2 > 4.0 {
                        escaped = true;
                    } else {
                        let new_zx = zx2 - zy2 + cx;
                        let new_zy = 2.0 * zx * zy + cy;
                        zx = new_zx;
                        zy = new_zy;
                        n += 1;
                    }
                }
            }
            iters[y * 3600 + x] = n;
        }
    }

    // Reduction 1: total iter count (modulo-saturated).
    let mut total_sink: i32 = 0;
    for idx in 0..W * H {
        total_sink = total_sink.wrapping_add(iters[idx]);
        if total_sink > 1_000_000_000 {
            total_sink -= 1_000_000_000;
        }
    }
    println!("{}", total_sink);

    // Reduction 2: in-set pixels.
    let mut in_set_count: i32 = 0;
    for idx in 0..W * H {
        if iters[idx] == MAX_ITER {
            in_set_count += 1;
        }
    }
    println!("{}", in_set_count);

    // Reduction 3: histogram of iteration counts.
    let mut hist = [0i32; 51];
    for idx in 0..W * H {
        hist[iters[idx] as usize] += 1;
    }
    let mut hist_sink: i32 = 0;
    for i in 0..51 {
        hist_sink = hist_sink.wrapping_add(hist[i] * i as i32);
        if hist_sink > 1_000_000_000 {
            hist_sink -= 1_000_000_000;
        }
    }
    println!("{}", hist_sink);

    println!("{}", iters[0]);
    println!("{}", iters[2000 * 3600 + 1500]);
    println!("{}", iters[3500 * 3600 + 3500]);
    println!("Done!");
}
