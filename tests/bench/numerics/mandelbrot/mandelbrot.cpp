// Mandelbrot set on a 3600 × 3600 grid, max 50 iterations.
// Equivalent to mandelbrot.axle / mandelbrot.rs.
//
// Compile with:
//   clang++ -O3 -std=c++17 -o mandelbrot_cpp_o3 mandelbrot.cpp

#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>

constexpr int W = 3600;
constexpr int H = 3600;
constexpr int MAX_ITER = 50;

int main() {
    int32_t* iters = static_cast<int32_t*>(calloc((size_t)W * H, sizeof(int32_t)));

    // Render — per-pixel z² + c escape iteration.
    for (int y = 0; y < H; ++y) {
        double cy = -2.0 + 4.0 * (double)y / 3600.0;
        for (int x = 0; x < W; ++x) {
            double cx = -2.0 + 4.0 * (double)x / 3600.0;
            double zx = 0.0;
            double zy = 0.0;
            int n = 0;
            bool escaped = false;
            for (int iter = 0; iter < MAX_ITER; ++iter) {
                if (!escaped) {
                    double zx2 = zx * zx;
                    double zy2 = zy * zy;
                    if (zx2 + zy2 > 4.0) {
                        escaped = true;
                    } else {
                        double new_zx = zx2 - zy2 + cx;
                        double new_zy = 2.0 * zx * zy + cy;
                        zx = new_zx;
                        zy = new_zy;
                        ++n;
                    }
                }
            }
            iters[y * 3600 + x] = n;
        }
    }

    // Reduction 1: total iter count (modulo-saturated to keep i32).
    int32_t totalSink = 0;
    for (int idx = 0; idx < W * H; ++idx) {
        totalSink = totalSink + iters[idx];
        if (totalSink > 1000000000) {
            totalSink = totalSink - 1000000000;
        }
    }
    printf("%d\n", totalSink);

    // Reduction 2: in-set pixels (n reached MAX_ITER).
    int32_t inSetCount = 0;
    for (int idx = 0; idx < W * H; ++idx) {
        if (iters[idx] == MAX_ITER) {
            ++inSetCount;
        }
    }
    printf("%d\n", inSetCount);

    // Reduction 3: histogram of iteration counts.
    int32_t hist[51] = {0};
    for (int idx = 0; idx < W * H; ++idx) {
        ++hist[iters[idx]];
    }
    int32_t histSink = 0;
    for (int i = 0; i < 51; ++i) {
        histSink = histSink + hist[i] * i;
        if (histSink > 1000000000) {
            histSink = histSink - 1000000000;
        }
    }
    printf("%d\n", histSink);

    printf("%d\n", iters[0]);
    printf("%d\n", iters[2000 * 3600 + 1500]);
    printf("%d\n", iters[3500 * 3600 + 3500]);
    printf("Done!\n");

    return 0;
}
