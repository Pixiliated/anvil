# A pipeline of functions passed as values, as bench/pipeline.anv.
import sys
from functools import reduce

MASK = (1 << 64) - 1


def main():
    n = int(sys.argv[1])
    xs = []
    x = 11
    for _ in range(n):
        x = (x * 6364136223846793005 + 1442695040888963407) & MASK
        xs.append(x >> 33)
    total = 0
    evens = 0
    for r in range(5):
        ys = list(map(lambda v: v * 3 + r, xs))
        zs = list(filter(lambda v: v % 7 != 0, ys))
        total += reduce(lambda a, v: a + v % 1000, zs, 0)
        evens += sum(1 for v in zs if v % 2 == 0)
    print(f"{total} {evens}")


main()
