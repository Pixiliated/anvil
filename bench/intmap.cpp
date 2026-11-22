// A map of numbers, as bench/intmap.anv.
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <unordered_map>

int main(int argc, char **argv) {
    if (argc < 2) return 2;
    long long n = std::atoll(argv[1]);
    std::unordered_map<int64_t, int64_t> counts;
    uint64_t x = 42;
    for (long long i = 0; i < n; i++) {
        x = x * 6364136223846793005ull + 1442695040888963407ull;
        counts[(int64_t)((x >> 1) % 1000000)]++;
    }
    long long found = 0;
    for (long long i = 0; i < n; i++) {
        x = x * 6364136223846793005ull + 1442695040888963407ull;
        if (counts.count((int64_t)((x >> 1) % 2000000))) found++;
    }
    long long low = 0;
    for (int64_t k = 0; k < 1000; k++) {
        auto it = counts.find(k);
        if (it != counts.end()) low += it->second;
    }
    std::printf("%zu keys, %lld found, %lld below a thousand\n", counts.size(), found, low);
    return 0;
}
