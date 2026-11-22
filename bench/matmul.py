# Matrix multiplication, as bench/matmul.anv (rows as lists, the inner loop over one row).
import sys


def main():
    n = int(sys.argv[1])
    mask = (1 << 64) - 1
    x = 42

    def draw():
        nonlocal x
        x = (x * 6364136223846793005 + 1442695040888963407) & mask
        return (x >> 11) / 9007199254740992.0 - 0.5

    a = [[draw() for _ in range(n)] for _ in range(n)]
    b = [[draw() for _ in range(n)] for _ in range(n)]
    c = [[0.0] * n for _ in range(n)]
    for i in range(n):
        ai = a[i]
        ci = c[i]
        for k in range(n):
            aik = ai[k]
            bk = b[k]
            for j in range(n):
                ci[j] += aik * bk[j]
    total = 0.0
    for row in c:
        for v in row:
            total += v
    print(f"{total:.6f} {c[n // 2][n // 2]:.9f}")


main()
