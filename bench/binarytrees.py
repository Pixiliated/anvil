# Binary trees, as bench/binarytrees.anv. A tree is a pair of trees, or None.
import sys


def make(depth):
    if depth == 0:
        return None
    return (make(depth - 1), make(depth - 1))


def check(t):
    if t is None:
        return 1
    return 1 + check(t[0]) + check(t[1])


def main():
    n = int(sys.argv[1])
    stretch = make(n + 1)
    print(f"stretch tree of depth {n + 1}: {check(stretch)} nodes")
    del stretch
    long_lived = make(n)
    depth = 4
    while depth <= n:
        rounds = 1 << (n - depth + 4)
        nodes = 0
        for _ in range(rounds):
            nodes += check(make(depth))
        print(f"{rounds} trees of depth {depth}: {nodes} nodes")
        depth += 2
    print(f"long lived tree of depth {n}: {check(long_lived)} nodes")


main()
