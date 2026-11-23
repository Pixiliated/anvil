# Fibonacci by plain recursion, as bench/fib.anv.
import sys


def fib(n):
    if n < 2:
        return n
    return fib(n - 1) + fib(n - 2)


n = int(sys.argv[1])
print(f"fib({n}) = {fib(n)}")
