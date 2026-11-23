// Comma-separated numbers, as bench/csvsum.anv.
#include <charconv>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <string>
#include <string_view>
#include <vector>

int main(int argc, char **argv) {
    if (argc < 2) return 2;
    int64_t n = std::atoll(argv[1]);
    std::string text;
    uint64_t x = 7;
    for (int64_t r = 0; r < n; r++) {
        for (int c = 0; c < 4; c++) {
            x = x * 6364136223846793005ull + 1442695040888963407ull;
            int64_t v = (int64_t)(x >> 34) - 500000000;
            if (c > 0) text += ',';
            text += std::to_string(v);
        }
        text += '\n';
    }
    int64_t sums[4] = {0, 0, 0, 0}, rows = 0;
    std::string_view all(text);
    std::vector<std::string_view> fields;
    size_t start = 0;
    while (start <= all.size()) {
        size_t end = all.find('\n', start);
        if (end == std::string_view::npos) end = all.size();
        std::string_view line = all.substr(start, end - start);
        start = end + 1;
        if (line.empty()) continue;
        fields.clear();
        size_t f = 0;
        while (true) {
            size_t comma = line.find(',', f);
            if (comma == std::string_view::npos) {
                fields.push_back(line.substr(f));
                break;
            }
            fields.push_back(line.substr(f, comma - f));
            f = comma + 1;
        }
        for (int c = 0; c < 4; c++) {
            int64_t v = 0;
            auto [p, ec] = std::from_chars(fields[c].data(), fields[c].data() + fields[c].size(), v);
            if (ec != std::errc() || p != fields[c].data() + fields[c].size()) return 3;
            sums[c] += v;
        }
        rows++;
    }
    std::printf("%lld rows, %lld bytes; sums %lld %lld %lld %lld\n", (long long)rows, (long long)text.size(),
                (long long)sums[0], (long long)sums[1], (long long)sums[2], (long long)sums[3]);
    return 0;
}
