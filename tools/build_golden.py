#!/usr/bin/env python3
"""Build the frozen golden set for ticket 05 from OPUS TED2020 raw en/vi.

Deterministic: same seed + same source zips => byte-identical cue selection
(order, splits, strata, must-keeps, synthesized timings).

Source: https://object.pouta.csc.fi/OPUS-TED2020/v1/raw/{en,vi}.zip
(TED2020 v1 raw XML, grouped by talk, aligned by segment id, no timings.)
License: TED talks carry the same license as the original sources
(CC BY-NC-ND 4.0 for TED2020). The golden JSON is therefore NOT committed
to git; rebuild it locally with this script (non-commercial, internal
measurement use). See docs/wiki/golden-set.md.

Timings are synthesized deterministically from source length and stratum
(the corpus ships none), so display-CPS strata are reproducible by
construction rather than measured from video.
"""

import argparse
import json
import os
import random
import re
import sys
import urllib.request
import xml.etree.ElementTree as ET
import zipfile
from collections import Counter, defaultdict

BASE_URL = "https://object.pouta.csc.fi/OPUS-TED2020/v1/raw"
LICENSE_NOTE = (
    "CC BY-NC-ND 4.0 (TED talks via OPUS TED2020 v1); not redistributed in git, "
    "rebuild with tools/build_golden.py"
)

STRATA_QUOTAS = {
    "impossible_window": 20,
    "fast_speech": 40,
    "must_condense": 40,
    "repetitions": 20,
    "terms_numbers_names": 60,
    "register_humour": 30,
    "general": 90,
}
QUOTA_ORDER = [
    "impossible_window",
    "repetitions",
    "register_humour",
    "must_condense",
    "fast_speech",
    "terms_numbers_names",
    "general",
]


def download(url, dest):
    if os.path.exists(dest) and os.path.getsize(dest) > 0:
        return dest
    os.makedirs(os.path.dirname(dest), exist_ok=True)
    print(f"downloading {url} -> {dest}", file=sys.stderr)
    urllib.request.urlretrieve(url, dest)
    return dest


def parse_talks(zpath):
    """talk_id -> {seg_id: text}"""
    talks = {}
    with zipfile.ZipFile(zpath) as z:
        for name in sorted(z.namelist()):
            if not name.endswith(".xml"):
                continue
            talk = os.path.splitext(os.path.basename(name))[0]
            root = ET.fromstring(z.read(name))
            segs = {}
            for s in root.iter("s"):
                text = " ".join("".join(s.itertext()).split())
                if text:
                    segs[s.get("id")] = text
            talks[talk] = segs
    return talks


def has_repetition(text):
    words = re.findall(r"[a-z']+", text.lower())
    trigrams = [tuple(words[i:i + 3]) for i in range(len(words) - 2)]
    return len(trigrams) != len(set(trigrams))


def extract_must_keep(text):
    keeps = []
    seen = set()

    def add(tok, kind):
        key = (tok.lower(), kind)
        if tok and key not in seen and len(keeps) < 4:
            seen.add(key)
            keeps.append({"text": tok, "kind": kind})

    for m in re.finditer(r"\d+(?:[.,]\d+)?", text):
        add(m.group(0), "number")
    for m in re.finditer(r"\b[A-Z]{2,}\b", text):
        add(m.group(0), "acronym")
    words = text.split()
    for i, w in enumerate(words):
        clean = w.strip("\"'()[]{}.,:;!?")
        if (
            i > 0
            and len(clean) >= 3
            and clean[:1].isupper()
            and clean[1:2].islower()
            and clean.isalpha()
        ):
            add(clean, "name")
    return keeps


def stratum_pools(cue):
    en, vi = cue["en"], cue["vi"]
    pools = set()
    if len(en) >= 60:
        pools.add("impossible_window")
        pools.add("fast_speech")
    if len(en) >= 55 and len(vi) > len(en) * 1.12:
        pools.add("must_condense")
    if has_repetition(en):
        pools.add("repetitions")
    if cue["prev_norm"] and cue["prev_norm"] == " ".join(en.lower().split()):
        pools.add("repetitions")
    if re.search(r"\(laughter\)|\(applause\)|laughter", en, re.I):
        pools.add("register_humour")
    if cue["must_keep"]:
        pools.add("terms_numbers_names")
    pools.add("general")
    return pools


def duration_ms(stratum, en, vi):
    if stratum == "impossible_window":
        return max(500, len(en) * 1000 // 45)
    if stratum == "fast_speech":
        return max(834, len(en) * 1000 // 22)
    if stratum == "must_condense":
        return max(834, len(vi) * 1000 // 24)
    return max(834, len(en) * 1000 // 15)


WINDOW = 10


def select_for_split(talk_cues, talk_set, quotas, target, rng):
    """Pick contiguous WINDOW-cue excerpts per talk so each lesson is a real
    excerpt (brief generation gets a genuine opening run). Stratum labels are
    assigned afterwards, quota-first, from each cue's pool membership."""
    windows = []
    for talk in sorted(talk_set):
        cues = talk_cues[talk]
        for start in range(0, len(cues) - WINDOW + 1, WINDOW):
            windows.append(cues[start:start + WINDOW])
    rng.shuffle(windows)

    remaining = dict(quotas)
    chosen_windows = []
    used = set()
    for w in windows:
        fresh = [c for c in w if c["key"] not in used]
        if len(fresh) < WINDOW:
            continue
        helps_special = any(
            s in c["pools"] and remaining.get(s, 0) > 0
            for c in fresh for s in QUOTA_ORDER if s != "general"
        )
        helps_general = remaining.get("general", 0) > 0
        if not (helps_special or helps_general):
            continue
        if not helps_special and chosen_windows and sum(remaining.values()) <= 0:
            break
        chosen_windows.append(fresh)
        used.update(c["key"] for c in fresh)
        # Tentatively consume quotas so later windows favour unfilled strata.
        taken = set()
        for s in QUOTA_ORDER:
            for c in fresh:
                if c["key"] in taken:
                    continue
                if s in c["pools"] and remaining.get(s, 0) > 0:
                    remaining[s] -= 1
                    taken.add(c["key"])
        total = sum(len(w) for w in chosen_windows)
        if total >= target and all(remaining.get(s, 0) <= 0 for s in QUOTA_ORDER if s != "general"):
            break

    selected_cues = [c for w in chosen_windows for c in w]

    # Label quota-first; leftovers become general.
    remaining = dict(quotas)
    labels = {}
    for s in QUOTA_ORDER:
        pool = [c for c in selected_cues if c["key"] not in labels and s in c["pools"]]
        rng.shuffle(pool)
        for c in pool[: remaining.get(s, 0)]:
            labels[c["key"]] = s
            remaining[s] -= 1
    for c in selected_cues:
        labels.setdefault(c["key"], "general")

    # Top up from individual unused cues if windows undershot a special
    # stratum (rare; keeps exact quotas achievable).
    if any(remaining.get(s, 0) > 0 for s in QUOTA_ORDER if s != "general"):
        all_cues = [c for t in sorted(talk_set) for c in talk_cues[t] if c["key"] not in used]
        for s in QUOTA_ORDER:
            if s == "general":
                continue
            pool = [c for c in all_cues if s in c["pools"] and c["key"] not in labels]
            rng.shuffle(pool)
            for c in pool[: remaining.get(s, 0)]:
                labels[c["key"]] = s
                selected_cues.append(c)
                remaining[s] -= 1

    chosen = [(c, labels[c["key"]]) for c in selected_cues]
    # Trim general excess (from the end) to hit the target exactly.
    if len(chosen) > target:
        excess = len(chosen) - target
        kept = []
        for c, s in reversed(chosen):
            if excess > 0 and s == "general":
                excess -= 1
                continue
            kept.append((c, s))
        chosen = list(reversed(kept))
    return chosen


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--out", required=True, help="output golden JSON path (keep out of git)")
    ap.add_argument("--cache", default=os.environ.get("TED2020_CACHE", ""), help="zip cache dir")
    ap.add_argument("--seed", type=int, default=42)
    ap.add_argument("--total", type=int, default=300)
    args = ap.parse_args()

    cache = args.cache or os.path.join(os.environ.get("TEMP", "."), "opencode", "ted2020")
    en_zip = download(f"{BASE_URL}/en.zip", os.path.join(cache, "en.zip"))
    vi_zip = download(f"{BASE_URL}/vi.zip", os.path.join(cache, "vi.zip"))
    en_talks = parse_talks(en_zip)
    vi_talks = parse_talks(vi_zip)

    rng = random.Random(args.seed)

    # Aligned cues per talk (exact segment-id match).
    talk_cues = {}
    all_talks = sorted(set(en_talks) & set(vi_talks))
    for talk in all_talks:
        en_segs, vi_segs = en_talks[talk], vi_talks[talk]
        pairs = []
        for seg_id in sorted(set(en_segs) & set(vi_segs), key=lambda s: [int(x) if x.isdigit() else x for x in re.split(r"(\d+)", s)]):
            en, vi = en_segs[seg_id], vi_segs[seg_id]
            if not (10 <= len(en) <= 400 and 10 <= len(vi) <= 400):
                continue
            pairs.append((seg_id, en, vi))
        cues = []
        for i, (seg_id, en, vi) in enumerate(pairs):
            prev_en = pairs[i - 1][1] if i > 0 else ""
            next_en = pairs[i + 1][1] if i + 1 < len(pairs) else ""
            cue = {
                "key": f"{talk}:{seg_id}",
                "talk": talk,
                "seg_id": seg_id,
                "en": en,
                "vi": vi,
                "prev": prev_en,
                "next": next_en,
                "prev_norm": " ".join(prev_en.lower().split()),
                "must_keep": extract_must_keep(en),
            }
            cue["pools"] = stratum_pools(cue)
            cues.append(cue)
        if cues:
            talk_cues[talk] = cues

    # Split talks into dev (70%) / regression (30%), seeded shuffle.
    talks = sorted(talk_cues)
    rng.shuffle(talks)
    cut = int(len(talks) * 0.7)
    dev_talks, reg_talks = set(talks[:cut]), set(talks[cut:])

    out_cues = []
    for split_name, talk_set, frac in (("dev", dev_talks, 0.7), ("regression", reg_talks, 0.3)):
        quotas = {s: max(1, round(q * frac)) for s, q in STRATA_QUOTAS.items()}
        target = round(args.total * frac)
        chosen = select_for_split(talk_cues, talk_set, quotas, target, rng)
        by_talk = defaultdict(list)
        for c, stratum in chosen:
            by_talk[c["talk"]].append((c, stratum))
        for talk in sorted(by_talk):
            cursor = 0
            items = sorted(by_talk[talk], key=lambda cs: [int(x) if x.isdigit() else x for x in re.split(r"(\d+)", cs[0]["seg_id"])])
            for cue, stratum in items:
                dur = duration_ms(stratum, cue["en"], cue["vi"])
                out_cues.append({
                    "id": f"{cue['talk']}-{cue['seg_id']}",
                    "lesson_id": cue["talk"],
                    "lesson_title": f"TED2020 talk {cue['talk'].removeprefix('ted2020-')}",
                    "split": split_name,
                    "stratum": stratum,
                    "source_text": cue["en"],
                    "reference_vi": cue["vi"],
                    "start_ms": cursor,
                    "end_ms": cursor + dur,
                    "must_keep": cue["must_keep"],
                    "context_prev": cue["prev"],
                    "context_next": cue["next"],
                })
                cursor += dur + 250

    golden = {
        "schema_version": 1,
        "dataset": {
            "name": "TED2020 golden (OPUS raw en/vi)",
            "source_url": f"{BASE_URL}/en.zip",
            "license": LICENSE_NOTE,
            "builder_seed": args.seed,
        },
        "cues": out_cues,
    }
    os.makedirs(os.path.dirname(os.path.abspath(args.out)), exist_ok=True)
    with open(args.out, "w", encoding="utf-8") as f:
        json.dump(golden, f, ensure_ascii=False, indent=1)
    counts = Counter((c["split"], c["stratum"]) for c in out_cues)
    print(f"wrote {len(out_cues)} cues -> {args.out}")
    for (split, stratum), n in sorted(counts.items()):
        print(f"  {split:11s} {stratum:20s} {n}")
    lessons = Counter(c["lesson_id"] for c in out_cues)
    print(f"  lessons: {len(lessons)} talks")


if __name__ == "__main__":
    main()
