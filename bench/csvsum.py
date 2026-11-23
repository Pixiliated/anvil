# Comma-separated numbers, as bench/csvsum.anv.
import sys

MASK = (1 << 64) - 1


def main():
    n = int(sys.argv[1])
    parts = []
    x = 7
    for _ in range(n):
        row = []
        for _ in range(4):
            x = (x * 6364136223846793005 + 1442695040888963407) & MASK
            row.append(str((x >> 34) - 500000000))
        parts.append(",".join(row))
        parts.append("\n")
    text = "".join(parts)
    sums = [0, 0, 0, 0]
    rows = 0
    for line in text.split("\n"):
        if not line:
            continue
        fields = line.split(",")
        for c in range(4):
            sums[c] += int(fields[c])
        rows += 1
    print(f"{rows} rows, {len(text)} bytes; sums {sums[0]} {sums[1]} {sums[2]} {sums[3]}")


main()
