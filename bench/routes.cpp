// Shortest routes, as bench/routes.anv.
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <functional>
#include <queue>
#include <utility>
#include <vector>

int main(int argc, char **argv) {
    if (argc < 2) return 2;
    int64_t side = std::atoll(argv[1]);
    int64_t cells = side * side;
    std::vector<int64_t> cost;
    uint64_t x = 9;
    for (int64_t i = 0; i < cells; i++) {
        x = x * 6364136223846793005ull + 1442695040888963407ull;
        cost.push_back((int64_t)(x >> 60) + 1);
    }
    std::vector<int64_t> dist(cells, INT64_MAX);
    dist[0] = 0;
    using Item = std::pair<int64_t, int64_t>;
    std::priority_queue<Item, std::vector<Item>, std::greater<Item>> todo;
    todo.push({0, 0});
    while (!todo.empty()) {
        auto [d, at] = todo.top();
        todo.pop();
        if (d > dist[at]) continue;
        int64_t r = at / side, c = at % side;
        for (int k = 0; k < 4; k++) {
            int64_t nr = r, nc = c;
            if (k == 0) nr = r - 1;
            else if (k == 1) nr = r + 1;
            else if (k == 2) nc = c - 1;
            else nc = c + 1;
            if (nr >= 0 && nr < side && nc >= 0 && nc < side) {
                int64_t to = nr * side + nc;
                int64_t nd = d + cost[to];
                if (nd < dist[to]) {
                    dist[to] = nd;
                    todo.push({nd, to});
                }
            }
        }
    }
    std::printf("%lld\n", (long long)dist[cells - 1]);
    return 0;
}
