// The Game of Life, as bench/life.anv: a byte a cell, as the other versions keep them.
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <vector>

int main(int argc, char **argv) {
    if (argc < 2) return 2;
    int64_t side = std::atoll(argv[1]);
    std::vector<std::vector<char>> grid;
    uint64_t x = 17;
    for (int64_t r = 0; r < side; r++) {
        std::vector<char> row;
        for (int64_t c = 0; c < side; c++) {
            x = x * 6364136223846793005ull + 1442695040888963407ull;
            row.push_back(x >> 62 == 0);
        }
        grid.push_back(row);
    }
    for (int gen = 0; gen < 20; gen++) {
        std::vector<std::vector<char>> fresh;
        for (int64_t r = 0; r < side; r++) {
            std::vector<char> row;
            for (int64_t c = 0; c < side; c++) {
                int n = 0;
                for (int64_t dr : {-1, 0, 1}) {
                    for (int64_t dc : {-1, 0, 1}) {
                        if (dr != 0 || dc != 0) {
                            int64_t rr = (r + dr + side) % side;
                            int64_t cc = (c + dc + side) % side;
                            if (grid[rr][cc]) n++;
                        }
                    }
                }
                row.push_back(n == 3 || (n == 2 && grid[r][c]));
            }
            fresh.push_back(row);
        }
        grid = fresh;
    }
    int64_t alive = 0;
    for (const auto &row : grid)
        for (char b : row) alive += b;
    std::printf("%lld\n", (long long)alive);
    return 0;
}
