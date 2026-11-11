/* O(n^2) gravitational N-body, f64, Plummer-softened. 1024 bodies with hashed
 * positions, velocities and masses; each step computes every acceleration from
 * all other bodies (sqrt and a division per pair), then kicks the velocities
 * and drifts the positions (semi-implicit Euler). Struct-of-arrays layout in
 * heap f64 arrays.
 * Stresses: f64 sqrt/div throughput, the inner loop's array loads (bounds
 * checks in Axle), a `j != i` skip inside a hot loop.
 * One line: the sums of the quantised x, y, z positions (x 1000, truncated)
 * and the quantised kinetic energy (x 1000, truncated).
 * Equivalent to nbody_f64.{axle,c,rs}.
 *
 * Compile with:
 *   clang++ -O3 -std=c++17 -ffp-contract=off -fno-math-errno -o nbody_f64_cpp_o3 nbody_f64.cpp
 */

#include <cmath>
#include <cstdint>
#include <cstdio>
#include <cstdlib>

#define N 1024
#define STEPS 300

static const double INV24 = 5.9604644775390625e-8;
static const double DT = 0.01;
static const double SOFT2 = 0.0025;

static inline uint32_t hash32(uint32_t x) {
    uint32_t h = x;
    h = h ^ (h >> 16);
    h = h * 0x7feb352du;
    h = h ^ (h >> 15);
    h = h * 0x846ca68bu;
    h = h ^ (h >> 16);
    return h;
}

static inline double unit(uint32_t h) {
    return (double)(h >> 8) * INV24;
}

int main(void) {
    double *x = (double *)calloc(N, sizeof(double));
    double *y = (double *)calloc(N, sizeof(double));
    double *z = (double *)calloc(N, sizeof(double));
    double *vx = (double *)calloc(N, sizeof(double));
    double *vy = (double *)calloc(N, sizeof(double));
    double *vz = (double *)calloc(N, sizeof(double));
    double *m = (double *)calloc(N, sizeof(double));
    double *ax = (double *)calloc(N, sizeof(double));
    double *ay = (double *)calloc(N, sizeof(double));
    double *az = (double *)calloc(N, sizeof(double));

    for (int32_t i = 0; i < N; ++i) {
        uint32_t b = (uint32_t)i * 8u;
        x[i] = (unit(hash32(b + 1u)) * 2.0 - 1.0) * 10.0;
        y[i] = (unit(hash32(b + 2u)) * 2.0 - 1.0) * 10.0;
        z[i] = (unit(hash32(b + 3u)) * 2.0 - 1.0) * 10.0;
        vx[i] = (unit(hash32(b + 4u)) * 2.0 - 1.0) * 0.5;
        vy[i] = (unit(hash32(b + 5u)) * 2.0 - 1.0) * 0.5;
        vz[i] = (unit(hash32(b + 6u)) * 2.0 - 1.0) * 0.5;
        m[i] = 0.5 + unit(hash32(b + 7u));
    }

    for (int32_t step = 0; step < STEPS; ++step) {
        for (int32_t i = 0; i < N; ++i) {
            double sx = 0.0;
            double sy = 0.0;
            double sz = 0.0;
            double xi = x[i];
            double yi = y[i];
            double zi = z[i];
            for (int32_t j = 0; j < N; ++j) {
                if (j == i) {
                    continue;
                }
                double dx = x[j] - xi;
                double dy = y[j] - yi;
                double dz = z[j] - zi;
                double r2 = dx * dx + dy * dy + dz * dz + SOFT2;
                double s = m[j] / (r2 * sqrt(r2));
                sx += dx * s;
                sy += dy * s;
                sz += dz * s;
            }
            ax[i] = sx;
            ay[i] = sy;
            az[i] = sz;
        }
        for (int32_t i = 0; i < N; ++i) {
            vx[i] = vx[i] + ax[i] * DT;
            vy[i] = vy[i] + ay[i] * DT;
            vz[i] = vz[i] + az[i] * DT;
            x[i] = x[i] + vx[i] * DT;
            y[i] = y[i] + vy[i] * DT;
            z[i] = z[i] + vz[i] * DT;
        }
    }

    int64_t px = 0;
    int64_t py = 0;
    int64_t pz = 0;
    double ke = 0.0;
    for (int32_t i = 0; i < N; ++i) {
        px += (int64_t)(x[i] * 1000.0);
        py += (int64_t)(y[i] * 1000.0);
        pz += (int64_t)(z[i] * 1000.0);
        ke += 0.5 * m[i] * (vx[i] * vx[i] + vy[i] * vy[i] + vz[i] * vz[i]);
    }
    printf("%lld %lld %lld %lld\n", (long long)px, (long long)py, (long long)pz, (long long)(ke * 1000.0));
    free(x); free(y); free(z); free(vx); free(vy); free(vz); free(m); free(ax); free(ay); free(az);
    return 0;
}
