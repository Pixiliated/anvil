// Matrix multiplication, as bench/matmul.anv.
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <vector>

int main(int argc, char **argv) {
    if (argc < 2) return 2;
    size_t n = (size_t)std::atoll(argv[1]);
    uint64_t x = 42;
    auto draw = [&]() {
        x = x * 6364136223846793005ull + 1442695040888963407ull;
        return (double)(x >> 11) / 9007199254740992.0 - 0.5;
    };
    std::vector<double> a(n * n), b(n * n), c(n * n, 0.0);
    for (auto &v : a) v = draw();
    for (auto &v : b) v = draw();
    for (size_t i = 0; i < n; i++)
        for (size_t k = 0; k < n; k++) {
            double aik = a[i * n + k];
            for (size_t j = 0; j < n; j++) c[i * n + j] += aik * b[k * n + j];
        }
    double sum = 0.0;
    for (double v : c) sum += v;
    std::printf("%.6f %.9f\n", sum, c[n / 2 * n + n / 2]);
    return 0;
}
