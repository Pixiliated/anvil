# Shortest routes, as bench/routes.anv.
import heapq
import sys

MASK = (1 << 64) - 1


def main():
    side = int(sys.argv[1])
    cells = side * side
    cost = []
    x = 9
    for _ in range(cells):
        x = (x * 6364136223846793005 + 1442695040888963407) & MASK
        cost.append((x >> 60) + 1)
    dist = [(1 << 63) - 1] * cells
    dist[0] = 0
    todo = [(0, 0)]
    while todo:
        d, at = heapq.heappop(todo)
        if d > dist[at]:
            continue
        r, c = divmod(at, side)
        for k in range(4):
            nr, nc = r, c
            if k == 0:
                nr = r - 1
            elif k == 1:
                nr = r + 1
            elif k == 2:
                nc = c - 1
            else:
                nc = c + 1
            if 0 <= nr < side and 0 <= nc < side:
                to = nr * side + nc
                nd = d + cost[to]
                if nd < dist[to]:
                    dist[to] = nd
                    heapq.heappush(todo, (nd, to))
    print(dist[cells - 1])


main()
