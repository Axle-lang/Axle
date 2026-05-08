#include <iostream>
#include <cstdlib>

int lcg(int state) {
    return state * 1664525 + 1013904223;
}

int hashStep(int h, int v) {
    return h * 31 + v;
}

// Tableaux globaux pour éviter le stack overflow (~100 Mo total)
bool sieve[10000000];   // ~10 Mo
int  bigArr[10000000];  // ~40 Mo
int  bigArr2[10000000]; // ~40 Mo
int  hist[2500000];     // ~10 Mo

int main() {

    int state = 12345;

    // ── A : Sieve of Eratosthenes 10M (~10 Mo) ──────────────────────────
    for (int idx = 0; idx < 10000000; idx++) { sieve[idx] = false; }

    int si = 2;
    while (si * si < 10000000) {
        if (!sieve[si]) {
            int sj = si * si;
            while (sj < 10000000) {
                sieve[sj] = true;
                sj = sj + si;
            }
        }
        si = si + 1;
    }

    int primeCount = 0;
    int primeSinkHash = 0;
    for (int k = 2; k < 10000000; k++) {
        if (!sieve[k]) {
            primeCount = primeCount + 1;
            primeSinkHash = primeSinkHash + k;
            if (primeSinkHash > 1000000000) {
                primeSinkHash = primeSinkHash - 1000000000;
            }
        }
    }
    std::cout << primeCount << "\n";
    std::cout << primeSinkHash << "\n";

    // ── B : Big LCG-filled array 10M × i32 (~40 Mo) ─────────────────────
    for (int idx = 0; idx < 10000000; idx++) {
        state = lcg(state);
        int v = state % 1000000;
        if (v < 0) { v = 0 - v; }
        bigArr[idx] = v;
    }

    int sumSink = 0;
    for (int pass = 0; pass < 5; pass++) {
        for (int idx = 0; idx < 10000000; idx++) {
            sumSink = sumSink + bigArr[idx];
            if (sumSink > 1000000000) {
                sumSink = sumSink - 1000000000;
            }
        }
    }
    std::cout << sumSink << "\n";

    // ── C : Strided rolling hash on bigArr (cache-unfriendly) ───────────
    int h = 1000003;
    int pos = 0;
    for (int iter = 0; iter < 10000000; iter++) {
        pos = pos + 7919;
        if (!(pos < 10000000)) { pos = pos - 10000000; }
        h = hashStep(h, bigArr[pos]);
        h = h + h * 1234567;
    }
    std::cout << h << "\n";

    // ── D : Second big array + cross-correlation hash (~40 Mo) ──────────
    for (int idx = 0; idx < 10000000; idx++) {
        state = lcg(state);
        int v = state % 1000000;
        if (v < 0) { v = 0 - v; }
        bigArr2[idx] = v;
    }

    int crossSink = 0;
    for (int idx = 0; idx < 10000000; idx++) {
        int prod = bigArr[idx] * (bigArr2[idx] % 100);
        crossSink = crossSink + prod;
        if (crossSink > 1000000000) {
            crossSink = crossSink - 1000000000;
        }
    }
    std::cout << crossSink << "\n";

    // ── E : Histogram + weighted sum (~10 Mo) ───────────────────────────
    for (int idx = 0; idx < 2500000; idx++) { hist[idx] = 0; }

    for (int idx = 0; idx < 10000000; idx++) {
        int bin = bigArr[idx] % 2500000;
        if (bin < 0) { bin = 0 - bin; }
        hist[bin] = hist[bin] + 1;
    }

    int histSink = 0;
    for (int idx = 0; idx < 2500000; idx++) {
        histSink = histSink + hist[idx] * idx;
        if (histSink > 1000000000) {
            histSink = histSink - 1000000000;
        }
    }
    std::cout << histSink << "\n";

    std::cout << "Done!\n";
    return 0;
}