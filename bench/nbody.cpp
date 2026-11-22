// N-body, as bench/nbody.anv: eight generated bodies, N steps of 0.001, energy before and after.
#include <cmath>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <vector>

static uint64_t next(uint64_t x) { return x * 6364136223846793005ull + 1442695040888963407ull; }
static double unit(uint64_t x) { return (double)(x >> 11) / 9007199254740992.0; }

struct Bodies {
    std::vector<double> px, py, pz, vx, vy, vz, mass;
};

static double energy(const Bodies &b) {
    size_t n = b.mass.size();
    double e = 0.0;
    for (size_t i = 0; i < n; i++) {
        e += 0.5 * b.mass[i] * (b.vx[i] * b.vx[i] + b.vy[i] * b.vy[i] + b.vz[i] * b.vz[i]);
        for (size_t j = i + 1; j < n; j++) {
            double dx = b.px[i] - b.px[j], dy = b.py[i] - b.py[j], dz = b.pz[i] - b.pz[j];
            e -= b.mass[i] * b.mass[j] / std::sqrt(dx * dx + dy * dy + dz * dz + 0.01);
        }
    }
    return e;
}

int main(int argc, char **argv) {
    if (argc < 2) return 2;
    long long steps = std::atoll(argv[1]);
    Bodies b;
    uint64_t x = 42;
    auto draw = [&]() {
        x = next(x);
        return unit(x);
    };
    for (int k = 0; k < 8; k++) {
        b.px.push_back(draw() * 20.0 - 10.0);
        b.py.push_back(draw() * 20.0 - 10.0);
        b.pz.push_back(draw() * 20.0 - 10.0);
        b.vx.push_back(draw() * 0.2 - 0.1);
        b.vy.push_back(draw() * 0.2 - 0.1);
        b.vz.push_back(draw() * 0.2 - 0.1);
        b.mass.push_back(draw() * 0.9 + 0.1);
    }
    std::printf("%.9f\n", energy(b));
    size_t n = b.mass.size();
    double dt = 0.001;
    for (long long s = 0; s < steps; s++) {
        for (size_t i = 0; i < n; i++) {
            for (size_t j = i + 1; j < n; j++) {
                double dx = b.px[i] - b.px[j], dy = b.py[i] - b.py[j], dz = b.pz[i] - b.pz[j];
                double d2 = dx * dx + dy * dy + dz * dz + 0.01;
                double mag = dt / (d2 * std::sqrt(d2));
                b.vx[i] -= dx * b.mass[j] * mag;
                b.vy[i] -= dy * b.mass[j] * mag;
                b.vz[i] -= dz * b.mass[j] * mag;
                b.vx[j] += dx * b.mass[i] * mag;
                b.vy[j] += dy * b.mass[i] * mag;
                b.vz[j] += dz * b.mass[i] * mag;
            }
        }
        for (size_t i = 0; i < n; i++) {
            b.px[i] += dt * b.vx[i];
            b.py[i] += dt * b.vy[i];
            b.pz[i] += dt * b.vz[i];
        }
    }
    std::printf("%.9f\n", energy(b));
    return 0;
}
