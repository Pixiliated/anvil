// Fibonacci by plain recursion, as bench/fib.anv.
#include <cstdint>
#include <cstdio>
#include <cstdlib>

static int64_t fib(int64_t n) {
    if (n < 2) return n;
    return fib(n - 1) + fib(n - 2);
}

int main(int argc, char **argv) {
    if (argc < 2) return 2;
    int64_t n = std::atoll(argv[1]);
    std::printf("fib(%lld) = %lld\n", (long long)n, (long long)fib(n));
    return 0;
}
