# Word counts, as bench/wordfreq.anv.
import sys


def main():
    n = int(sys.argv[1])
    syllables = ["ka", "lo", "mi", "ne", "ru", "so", "ta", "vi", "bel", "dor", "fen", "gal", "hor", "jun", "kel", "mar"]
    mask = (1 << 64) - 1
    words = []
    x = 42
    for _ in range(n):
        x = (x * 6364136223846793005 + 1442695040888963407) & mask
        parts = (x >> 62) + 1
        words.append("".join(syllables[(x >> (20 + 4 * k)) & 15] for k in range(parts)))
    text = " ".join(words)
    counts = {}
    for word in text.split(" "):
        counts[word] = counts.get(word, 0) + 1
    entries = sorted((-c, w) for w, c in counts.items())
    print(f"{len(counts)} different words")
    for c, w in entries[:10]:
        print(f"{w} {-c}")


main()
