# Records sorted by a comparison passed as a function, as bench/records.anv.
import sys
from functools import cmp_to_key

MASK = (1 << 64) - 1


def before(a, b):
    if a[0] != b[0]:
        return -1 if a[0] < b[0] else 1
    return -1 if a[1] > b[1] else (1 if a[1] < b[1] else 0)


def main():
    n = int(sys.argv[1])
    xs = []
    x = 5
    for i in range(n):
        x = (x * 6364136223846793005 + 1442695040888963407) & MASK
        xs.append((x >> 40, i))
    xs.sort(key=cmp_to_key(before))
    h = 0
    for key, ident in xs:
        h = (h * 31 + key + ident) % 1000000007
    print(h)


main()
