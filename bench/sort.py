# Sorting, as bench/sort.anv.
import sys


def main():
    n = int(sys.argv[1])
    mask = (1 << 64) - 1
    top = 1 << 63
    xs = []
    x = 42
    for _ in range(n):
        x = (x * 6364136223846793005 + 1442695040888963407) & mask
        xs.append(x - (1 << 64) if x >= top else x)
    xs.sort()
    check = 0
    for i, v in enumerate(xs):
        check += (v >> 32) * (i % 7)
    print(f"{xs[0]} {xs[n // 2]} {xs[n - 1]} {check}")


main()
