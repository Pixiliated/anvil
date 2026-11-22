# A map of numbers, as bench/intmap.anv.
import sys


def main():
    n = int(sys.argv[1])
    mask = (1 << 64) - 1
    counts = {}
    x = 42
    for _ in range(n):
        x = (x * 6364136223846793005 + 1442695040888963407) & mask
        key = (x >> 1) % 1000000
        counts[key] = counts.get(key, 0) + 1
    found = 0
    for _ in range(n):
        x = (x * 6364136223846793005 + 1442695040888963407) & mask
        if (x >> 1) % 2000000 in counts:
            found += 1
    low = sum(counts.get(k, 0) for k in range(1000))
    print(f"{len(counts)} keys, {found} found, {low} below a thousand")


main()
