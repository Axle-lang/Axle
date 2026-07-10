#include <cstdint>
#include <cstdio>
#include <vector>
#include <algorithm>
int main() {
    const int64_t n = 2000000;
    std::vector<int64_t> v;
    v.reserve(n);
    int64_t seed = 12345;
    for (int64_t i = 0; i < n; i++) {
        seed = (seed * 48271) % 2147483647;
        v.push_back(seed % 1000000);
    }
    std::sort(v.begin(), v.end());
    int64_t sum = 0;
    for (int64_t i = 0; i < n; i++) sum += v[i];
    printf("%lld\n", (long long)sum);
    printf("%lld\n", (long long)v[0]);
    printf("%lld\n", (long long)v[n / 2]);
    printf("%lld\n", (long long)v[n - 1]);
    return 0;
}
