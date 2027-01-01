#!/usr/bin/python3
"""Makes src/keyboard/english.zst, what the keyboard knows about English and emoji.

    make-words.py WORDS SENTENCES EMOJI OUTPUT

WORDS      en_US_wordlist.combined.gz of Android's LatinIME (Apache License 2.0):
           android.googlesource.com/platform/packages/inputmethods/LatinIME, dictionaries/
SENTENCES  eng_sentences.tsv.bz2 of Tatoeba (CC BY 2.0 FR): downloads.tatoeba.org/exports/per_language/eng/
EMOJI      emoji-test.txt of Unicode: unicode.org/Public/emoji/

Only counts of words that follow each other are taken from the sentences. The result has three
parts with an empty line in between, and tabs between the fields:

    word, how common (1 to 222), and "!" if it is never to be suggested
    number of a word (0 is the beginning of a sentence), then number of a next word and its
        rareness (-16 ln p) in turns
    emoji, name, and the five with a skin tone; a line with "#" begins a group
"""
import bz2
import collections
import gzip
import math
import re
import subprocess
import sys

WORD = re.compile(r"[^\W\d_]+(?:['-][^\W\d_]+)*")
# The sentences are full of these, because their authors write for each other.
STOCK = re.compile(r"\b(Tom|Mary|Boston|Australia|Tatoeba|Esperanto|Sami|Layla|Ziri|Yanni|Skura|Mennad|Algeria|Kabyle|"
                   r"Berber|Kabylie|Algerian|Algiers|John|Jackson)\b")
# Everyday words of messages that the list lacks, only knows in capitals, or counts as rare.
EXTRA = {
    "hello": 150, "hi": 150, "hey": 145, "thanks": 150, "tomorrow": 140, "tonight": 140, "dinner": 135, "mom": 130, "dad": 130,
    "gonna": 125,
    "ok": 150, "lol": 135, "hahaha": 110, "hmm": 120, "btw": 120, "omg": 120, "idk": 120, "imo": 100, "brb": 105,
    "ttyl": 95, "thx": 105, "pls": 105, "plz": 95, "cuz": 100, "ya": 105, "nah": 110, "tbh": 100, "lmk": 105, "jk": 100,
    "asap": 115, "fyi": 105, "selfie": 105, "selfies": 90, "emojis": 95, "wifi": 110, "Wi-Fi": 105, "hashtag": 95,
    "unfollow": 85, "COVID": 105, "vape": 80, "meme": 100, "memes": 100, "vlog": 85, "crypto": 95, "bitcoin": 95,
    "AirPods": 85, "TikTok": 95, "Uber": 105, "DoorDash": 85, "Venmo": 90, "Linux": 105, "hangry": 75, "Tabula": 90,
    "TabulaOS": 80}
TONES = ("light skin tone", "medium-light skin tone", "medium skin tone", "medium-dark skin tone", "dark skin tone")


def words_from(path):
    words = {}
    with gzip.open(path, "rt", encoding="utf-8") as lines:
        for line in lines:
            match = re.match(r" word=([^,]+),f=(\d+),flags=([^,]*)", line)
            if not match or not WORD.fullmatch(match[1]) or not int(match[2]):
                continue
            word, common, flags = match[1], int(match[2]), match[3].split(":")
            # Letters of the alphabet are no words, apart from two.
            if len(word) == 1 and word not in ("a", "I"):
                continue
            words[word] = (common, "offensive" in flags)
    for word, common in EXTRA.items():
        words[word] = (max(common, words.get(word, (0,))[0]), False)
    return dict(sorted(words.items(), key=lambda item: (-item[1][0], item[0])))


def followers(path, words):
    numbers = {word: number for number, word in enumerate(words, 1)}
    def number(word, first):
        if first and word.lower() in numbers:
            return numbers[word.lower()]
        return numbers.get(word)
    pairs, seen = collections.defaultdict(collections.Counter), set()
    with bz2.open(path, "rt", encoding="utf-8") as lines:
        for line in lines:
            text = line.rstrip("\n").split("\t")[-1].replace("’", "'")
            if text in seen or STOCK.search(text):
                continue
            seen.add(text)
            for clause in re.split(r"[.?!]+\s+|[,;:\"()]", text):
                before, first = 0, text.startswith(clause)
                for word in WORD.findall(clause):
                    now = number(word, before == 0)
                    # Only the beginning of the sentence counts as one.
                    if now and before is not None and (before or first):
                        pairs[before][now] += 1
                    before = now
    for before, counts in sorted(pairs.items()):
        total = sum(counts.values())
        if total < 25:
            continue
        best = [(now, count) for now, count in counts.most_common(24 if before else 60) if count >= 4]
        if best:
            yield before, [(now, min(255, round(-16 * math.log(count / total)))) for now, count in best]


def emoji_from(path):
    group, order, tones = None, [], collections.defaultdict(dict)
    with open(path, encoding="utf-8") as lines:
        for line in lines:
            if line.startswith("# group:"):
                group = line.split(":", 1)[1].strip()
                order.append(("#", group))
            match = re.match(r"([0-9A-F ]+?)\s*; fully-qualified\s*# \S+ E[\d.]+ (.+)", line)
            if not match or group == "Component":
                continue
            text, name = "".join(chr(int(code, 16)) for code in match[1].split()), match[2].strip()
            plain, _, kind = name.partition(": ")
            kinds = kind.split(", ") if kind else []
            if kinds and kinds[0] in TONES:
                rest = ", ".join(kinds[1:])
                if not any("skin tone" in other for other in kinds[1:]):
                    tones[plain + (": " + rest if rest else "")][TONES.index(kinds[0])] = text
            elif "skin tone" not in name:
                order.append((text, name))
    for text, name in order:
        if text == "#":
            if name != "Component":
                yield f"#\t{name}"
        else:
            # Of couples only those with one tone for both.
            five = tones.get(name, {})
            yield "\t".join([text, name] + ([five[tone] for tone in range(5)] if len(five) == 5 else []))


def main():
    source, sentences, emoji, output = sys.argv[1:]
    words = words_from(source)
    lines = [f"{word}\t{common}" + ("\t!" if hidden else "") for word, (common, hidden) in words.items()]
    lines.append("")
    for before, after in followers(sentences, words):
        lines.append("\t".join(map(str, [before, *(part for pair in after for part in pair)])))
    lines.append("")
    lines.extend(emoji_from(emoji))
    data = ("\n".join(lines) + "\n").encode()
    subprocess.run(["zstd", "-19", "--ultra", "-22", "-q", "-f", "-o", output], input=data, check=True)
    print(f"{len(words)} words, {len(data)} bytes")


if __name__ == "__main__":
    main()
