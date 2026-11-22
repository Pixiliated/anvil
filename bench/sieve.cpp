// Sieve of Eratosthenes, as bench/sieve.anv.
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <vector>

int main(int argc, char **argv) {
    if (argc < 2) return 2;
    int64_t n = std::atoll(argv[1]);
    std::vector<char> composite((size_t)n, 0);
    for (int64_t i = 2; i * i < n; i++) {
        if (!composite[i]) {
            for (int64_t j = i * i; j < n; j += i) composite[j] = 1;
        }
    }
    int64_t count = 0, sum = 0;
    for (int64_t k = 2; k < n; k++) {
        if (!composite[k]) {
            count++;
            sum += k;
        }
    }
    std::printf("%lld primes below %lld, summing to %lld\n", (long long)count, (long long)n, (long long)sum);
    return 0;
}
