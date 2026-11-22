// Mandelbrot, as bench/mandel.anv.
#include <cstdint>
#include <cstdio>
#include <cstdlib>

int main(int argc, char **argv) {
    if (argc < 2) return 2;
    int64_t n = std::atoll(argv[1]);
    double side = (double)n;
    int64_t total = 0, inside = 0;
    for (int64_t y = 0; y < n; y++) {
        double ci = (double)y * 2.5 / side - 1.25;
        for (int64_t x = 0; x < n; x++) {
            double cr = (double)x * 2.5 / side - 2.0;
            double zr = 0.0, zi = 0.0;
            int64_t i = 0;
            while (i < 100 && zr * zr + zi * zi <= 4.0) {
                double t = zr * zr - zi * zi + cr;
                zi = 2.0 * zr * zi + ci;
                zr = t;
                i++;
            }
            total += i;
            if (i == 100) inside++;
        }
    }
    std::printf("%lld rounds, %lld inside\n", (long long)total, (long long)inside);
    return 0;
}
