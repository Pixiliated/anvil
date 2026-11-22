// Pancake flips, as bench/fannkuch.anv: every permutation in lexicographic order.
#include <algorithm>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <vector>

int main(int argc, char **argv) {
    if (argc < 2) return 2;
    int n = std::atoi(argv[1]);
    std::vector<int64_t> perm(n), p(n);
    for (int i = 0; i < n; i++) perm[i] = i;
    int64_t flips_most = 0, checksum = 0, k = 0;
    do {
        std::copy(perm.begin(), perm.end(), p.begin());
        int64_t flips = 0;
        while (p[0] != 0) {
            std::reverse(p.begin(), p.begin() + p[0] + 1);
            flips++;
        }
        flips_most = std::max(flips_most, flips);
        checksum += k % 2 == 0 ? flips : -flips;
        k++;
    } while (std::next_permutation(perm.begin(), perm.end()));
    std::printf("%lld\nPfannkuchen(%d) = %lld\n", (long long)checksum, n, (long long)flips_most);
    return 0;
}
