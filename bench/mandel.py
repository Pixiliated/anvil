# Mandelbrot, as bench/mandel.anv.
import sys


def main():
    n = int(sys.argv[1])
    side = float(n)
    total = 0
    inside = 0
    for y in range(n):
        ci = y * 2.5 / side - 1.25
        for x in range(n):
            cr = x * 2.5 / side - 2.0
            zr = 0.0
            zi = 0.0
            i = 0
            while i < 100 and zr * zr + zi * zi <= 4.0:
                t = zr * zr - zi * zi + cr
                zi = 2.0 * zr * zi + ci
                zr = t
                i += 1
            total += i
            if i == 100:
                inside += 1
    print(f"{total} rounds, {inside} inside")


main()
