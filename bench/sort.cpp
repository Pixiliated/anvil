// Sorting, as bench/sort.anv.
#include <algorithm>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <vector>

int main(int argc, char **argv) {
    if (argc < 2) return 2;
    size_t n = (size_t)std::atoll(argv[1]);
    std::vector<int64_t> xs;
    xs.reserve(n);
    uint64_t x = 42;
    for (size_t i = 0; i < n; i++) {
        x = x * 6364136223846793005ull + 1442695040888963407ull;
        xs.push_back((int64_t)x);
    }
    std::sort(xs.begin(), xs.end());
    int64_t check = 0;
    for (size_t i = 0; i < n; i++) check += (xs[i] >> 32) * (int64_t)(i % 7);
    std::printf("%lld %lld %lld %lld\n", (long long)xs[0], (long long)xs[n / 2], (long long)xs[n - 1], (long long)check);
    return 0;
}
