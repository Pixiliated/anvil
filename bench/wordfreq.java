// Word counts, as bench/wordfreq.anv.
import java.util.ArrayList;
import java.util.HashMap;
import java.util.Map;

class Main {
    public static void main(String[] args) {
        int n = Integer.parseInt(args[0]);
        String[] syllables = {"ka", "lo", "mi", "ne", "ru", "so", "ta", "vi", "bel", "dor", "fen", "gal", "hor", "jun", "kel", "mar"};
        StringBuilder text = new StringBuilder();
        long x = 42;
        for (int w = 0; w < n; w++) {
            x = x * 6364136223846793005L + 1442695040888963407L;
            if (w > 0) text.append(' ');
            long parts = (x >>> 62) + 1;
            for (int k = 0; k < parts; k++) text.append(syllables[(int) ((x >>> (20 + 4 * k)) & 15)]);
        }
        HashMap<String, Integer> counts = new HashMap<>();
        for (String word : text.toString().split(" ", -1)) counts.merge(word, 1, Integer::sum);
        ArrayList<Map.Entry<String, Integer>> entries = new ArrayList<>(counts.entrySet());
        // Most first, then the word bytewise (the words are ASCII, so by char).
        entries.sort((a, b) -> !a.getValue().equals(b.getValue()) ? b.getValue() - a.getValue() : a.getKey().compareTo(b.getKey()));
        StringBuilder out = new StringBuilder();
        out.append(counts.size()).append(" different words\n");
        for (int i = 0; i < 10 && i < entries.size(); i++)
            out.append(entries.get(i).getKey()).append(' ').append(entries.get(i).getValue()).append('\n');
        System.out.print(out);
    }
}
