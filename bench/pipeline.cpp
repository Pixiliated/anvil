// A pipeline of functions passed as values, as bench/pipeline.anv.
#include <algorithm>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <numeric>
#include <vector>

int main(int argc, char **argv) {
    if (argc < 2) return 2;
    int64_t n = std::atoll(argv[1]);
    std::vector<int64_t> xs;
    uint64_t x = 11;
    for (int64_t i = 0; i < n; i++) {
        x = x * 6364136223846793005ull + 1442695040888963407ull;
        xs.push_back((int64_t)(x >> 33));
    }
    int64_t total = 0, evens = 0;
    for (int64_t round = 0; round < 5; round++) {
        std::vector<int64_t> ys(xs.size());
        std::transform(xs.begin(), xs.end(), ys.begin(), [round](int64_t v) { return v * 3 + round; });
        ys.erase(std::remove_if(ys.begin(), ys.end(), [](int64_t v) { return v % 7 == 0; }), ys.end());
        total += std::accumulate(ys.begin(), ys.end(), (int64_t)0, [](int64_t a, int64_t v) { return a + v % 1000; });
        evens += std::count_if(ys.begin(), ys.end(), [](int64_t v) { return v % 2 == 0; });
    }
    std::printf("%lld %lld\n", (long long)total, (long long)evens);
    return 0;
}
