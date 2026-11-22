# N-body, as bench/nbody.anv: eight generated bodies, N steps of 0.001, energy before and after.
import sys
from math import sqrt

M = (1 << 64) - 1


def main():
    steps = int(sys.argv[1])
    x = 42

    def draw():
        nonlocal x
        x = (x * 6364136223846793005 + 1442695040888963407) & M
        return (x >> 11) / 9007199254740992.0

    px, py, pz, vx, vy, vz, mass = [], [], [], [], [], [], []
    for _ in range(8):
        px.append(draw() * 20.0 - 10.0)
        py.append(draw() * 20.0 - 10.0)
        pz.append(draw() * 20.0 - 10.0)
        vx.append(draw() * 0.2 - 0.1)
        vy.append(draw() * 0.2 - 0.1)
        vz.append(draw() * 0.2 - 0.1)
        mass.append(draw() * 0.9 + 0.1)
    n = len(mass)

    def energy():
        e = 0.0
        for i in range(n):
            e += 0.5 * mass[i] * (vx[i] * vx[i] + vy[i] * vy[i] + vz[i] * vz[i])
            for j in range(i + 1, n):
                dx = px[i] - px[j]
                dy = py[i] - py[j]
                dz = pz[i] - pz[j]
                e -= mass[i] * mass[j] / sqrt(dx * dx + dy * dy + dz * dz + 0.01)
        return e

    print(f"{energy():.9f}")
    dt = 0.001
    pairs = [(i, j) for i in range(n) for j in range(i + 1, n)]
    for _ in range(steps):
        for i, j in pairs:
            dx = px[i] - px[j]
            dy = py[i] - py[j]
            dz = pz[i] - pz[j]
            d2 = dx * dx + dy * dy + dz * dz + 0.01
            mag = dt / (d2 * sqrt(d2))
            mj = mass[j]
            mi = mass[i]
            vx[i] -= dx * mj * mag
            vy[i] -= dy * mj * mag
            vz[i] -= dz * mj * mag
            vx[j] += dx * mi * mag
            vy[j] += dy * mi * mag
            vz[j] += dz * mi * mag
        for i in range(n):
            px[i] += dt * vx[i]
            py[i] += dt * vy[i]
            pz[i] += dt * vz[i]
    print(f"{energy():.9f}")


main()
