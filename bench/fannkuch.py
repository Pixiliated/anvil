# Pancake flips, as bench/fannkuch.anv: every permutation in lexicographic order.
import sys
from itertools import permutations


def main():
    n = int(sys.argv[1])
    flips_most = 0
    checksum = 0
    # itertools.permutations of a sorted range gives lexicographic order.
    for k, perm in enumerate(permutations(range(n))):
        p = list(perm)
        flips = 0
        first = p[0]
        while first != 0:
            p[: first + 1] = p[first::-1]
            flips += 1
            first = p[0]
        if flips > flips_most:
            flips_most = flips
        checksum += flips if k % 2 == 0 else -flips
    print(checksum)
    print(f"Pfannkuchen({n}) = {flips_most}")


main()
