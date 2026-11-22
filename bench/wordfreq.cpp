// Word counts, as bench/wordfreq.anv.
#include <algorithm>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <string>
#include <string_view>
#include <unordered_map>
#include <utility>
#include <vector>

int main(int argc, char **argv) {
    if (argc < 2) return 2;
    long long n = std::atoll(argv[1]);
    const char *syllables[] = {"ka", "lo", "mi", "ne", "ru", "so", "ta", "vi",
                               "bel", "dor", "fen", "gal", "hor", "jun", "kel", "mar"};
    std::string text;
    uint64_t x = 42;
    for (long long w = 0; w < n; w++) {
        x = x * 6364136223846793005ull + 1442695040888963407ull;
        if (w > 0) text.push_back(' ');
        uint64_t parts = (x >> 62) + 1;
        for (uint64_t k = 0; k < parts; k++) text += syllables[(x >> (20 + 4 * k)) & 15];
    }
    std::unordered_map<std::string_view, long long> counts;
    size_t start = 0;
    for (size_t i = 0; i <= text.size(); i++) {
        if (i == text.size() || text[i] == ' ') {
            counts[std::string_view(text).substr(start, i - start)]++;
            start = i + 1;
        }
    }
    std::vector<std::pair<long long, std::string_view>> entries;
    entries.reserve(counts.size());
    for (auto &e : counts) entries.emplace_back(-e.second, e.first);
    std::sort(entries.begin(), entries.end());
    std::printf("%zu different words\n", counts.size());
    for (size_t i = 0; i < 10 && i < entries.size(); i++)
        std::printf("%.*s %lld\n", (int)entries[i].second.size(), entries[i].second.data(), -entries[i].first);
    return 0;
}
