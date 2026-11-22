// Spectral norm, as bench/spectral.anv.
#include <cmath>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <vector>

static double a(int64_t i, int64_t j) { return 1.0 / (double)((i + j) * (i + j + 1) / 2 + i + 1); }

static std::vector<double> times(const std::vector<double> &v) {
    size_t n = v.size();
    std::vector<double> out(n);
    for (size_t i = 0; i < n; i++) {
        double sum = 0.0;
        for (size_t j = 0; j < n; j++) sum += a((int64_t)i, (int64_t)j) * v[j];
        out[i] = sum;
    }
    return out;
}

static std::vector<double> times_transposed(const std::vector<double> &v) {
    size_t n = v.size();
    std::vector<double> out(n);
    for (size_t i = 0; i < n; i++) {
        double sum = 0.0;
        for (size_t j = 0; j < n; j++) sum += a((int64_t)j, (int64_t)i) * v[j];
        out[i] = sum;
    }
    return out;
}

int main(int argc, char **argv) {
    if (argc < 2) return 2;
    size_t n = (size_t)std::atoll(argv[1]);
    std::vector<double> u(n, 1.0), v;
    for (int k = 0; k < 10; k++) {
        v = times_transposed(times(u));
        u = times_transposed(times(v));
    }
    double vbv = 0.0, vv = 0.0;
    for (size_t i = 0; i < n; i++) {
        vbv += u[i] * v[i];
        vv += v[i] * v[i];
    }
    std::printf("%.9f\n", std::sqrt(vbv / vv));
    return 0;
}
