# Sieve of Eratosthenes, as bench/sieve.anv (striking out by slices, as Python is written).
import sys


def main():
    n = int(sys.argv[1])
    composite = bytearray(n)
    i = 2
    while i * i < n:
        if not composite[i]:
            composite[i * i :: i] = b"\x01" * len(range(i * i, n, i))
        i += 1
    count = 0
    total = 0
    for k in range(2, n):
        if not composite[k]:
            count += 1
            total += k
    print(f"{count} primes below {n}, summing to {total}")


main()
