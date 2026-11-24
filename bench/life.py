# The Game of Life, as bench/life.anv.
import sys

MASK = (1 << 64) - 1


def main():
    side = int(sys.argv[1])
    grid = []
    x = 17
    for _ in range(side):
        row = []
        for _ in range(side):
            x = (x * 6364136223846793005 + 1442695040888963407) & MASK
            row.append(x >> 62 == 0)
        grid.append(row)
    for _ in range(20):
        fresh = []
        for r in range(side):
            row = []
            for c in range(side):
                n = 0
                for dr in (-1, 0, 1):
                    for dc in (-1, 0, 1):
                        if dr != 0 or dc != 0:
                            if grid[(r + dr + side) % side][(c + dc + side) % side]:
                                n += 1
                row.append(n == 3 or (n == 2 and grid[r][c]))
            fresh.append(row)
        grid = fresh
    print(sum(sum(1 for b in row if b) for row in grid))


main()
