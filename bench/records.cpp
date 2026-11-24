// Records sorted by a comparison passed as a function, as bench/records.anv.
#include <algorithm>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <utility>
#include <vector>

int main(int argc, char **argv) {
    if (argc < 2) return 2;
    int64_t n = std::atoll(argv[1]);
    std::vector<std::pair<int64_t, int64_t>> xs;
    uint64_t x = 5;
    for (int64_t i = 0; i < n; i++) {
        x = x * 6364136223846793005ull + 1442695040888963407ull;
        xs.push_back({(int64_t)(x >> 40), i});
    }
    std::stable_sort(xs.begin(), xs.end(), [](const auto &a, const auto &b) {
        return a.first < b.first || (a.first == b.first && a.second > b.second);
    });
    int64_t h = 0;
    for (const auto &[key, id] : xs) h = (h * 31 + key + id) % 1000000007;
    std::printf("%lld\n", (long long)h);
    return 0;
}
