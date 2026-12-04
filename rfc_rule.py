"""The asset rule of gripsack#320 / the 0.7 RFC, written down literally, plus two tie-breaks.

Literal rule: keep Linux x86_64 assets; drop checksums, signatures, SBOMs, source archives and
distribution packages; prefer musl or static, then an archive over a bare binary; refuse if more
than one remains.
Tie-breaks (proposed in #492): T0 drop Android; T1 one name in several archive formats -> fixed
order; T2 the base name beats names that add words to it (atuin vs atuin-server).

usage: rfc_rule.py DATA_DIR      (reads DATA_DIR/truth.json and DATA_DIR/assets/NAME.json)
"""
import json, re, sys

ARCH = re.compile(r"(?i)(?<![a-z0-9])(x86[_-]64|amd64|x64)(?![a-z0-9])")
LINUX = re.compile(r"(?i)linux")
DROP = re.compile(
    r"(?i)(\.(sha256|sha256sum|sha512|sha1|md5|sig|asc|pem|crt|cert|minisig|sbom|spdx|cdx|intoto|jsonl|json|txt"
    r"|deb|rpm|apk|appimage|zsync|msi|exe|dmg|pkg)$|\.pkg\.tar\.[a-z]+$|\.sbom\.|\.spdx\.|checksums?|sha256sums"
    r"|source|src\b|-debuginfo|\.dSYM|-dbg|debug)")
ARCHIVE = re.compile(r"(?i)\.(tar\.(gz|xz|zst|bz2)|tgz|txz|tbz2?|zip)$")
MUSL = re.compile(r"(?i)(musl|static)")
GNU = re.compile(r"(?i)(gnu|glibc)")
ORDER = [".tar.gz", ".tgz", ".tar.xz", ".txz", ".tar.zst", ".tar.bz2", ".zip"]
PLATFORM_WORD = re.compile(r"(?i)^(v?\d[\w.]*|linux|unknown|x86|64|x86_64|amd64|x64|musl|gnu|glibc|static|pc)$")


def literal(names, libc="musl"):
    """-> (candidates after the platform filter, what the literal rule leaves)"""
    c = [n for n in names if LINUX.search(n) and ARCH.search(n) and not DROP.search(n)]
    stage1 = list(c)
    pref = [n for n in c if (MUSL if libc == "musl" else GNU).search(n)]
    if pref:
        c = pref
    arch = [n for n in c if ARCHIVE.search(n)]
    if arch:
        c = arch
    return stage1, c


def stem(n):
    m = ARCHIVE.search(n)
    return n[: m.start()] if m else n


def words(n):
    return frozenset(w.lower() for w in re.split(r"[-_.]+", stem(n)) if w and not PLATFORM_WORD.match(w))


def tiebreak(c):
    c = [n for n in c if "android" not in n.lower()]                                   # T0
    by = {}
    for n in c:
        by.setdefault(stem(n), []).append(n)
    c = [min(v, key=lambda n: next((i for i, e in enumerate(ORDER) if n.endswith(e)), 99)) for v in by.values()]  # T1
    if len(c) > 1:                                                                      # T2
        base = [n for n in c if all(words(n) < words(m) for m in c if m != n)]
        if len(base) == 1:
            c = base
    return c


if __name__ == "__main__":
    D = sys.argv[1]
    truth = json.load(open(f"{D}/truth.json"))
    res = {}
    count = {"literal": 0, "tiebreak": 0}
    for name in sorted(truth):
        names = [a["name"] for a in json.load(open(f"{D}/assets/{name}.json"))["assets"]]
        want = truth[name]["asset"]
        stage1, lit = literal(names)
        tb = tiebreak(lit)
        count["literal"] += lit == [want]
        count["tiebreak"] += tb == [want]
        res[name] = {"truth": want, "candidates": stage1, "literal": lit, "tiebreak": tb}
        if lit != [want]:
            verdict = "SAME" if tb == [want] else ("DIFFERENT" if len(tb) == 1 else "REFUSE")
            print(f"{name:10} literal leaves {len(lit)}: {lit}\n{'':10} with tie-breaks: {tb} -> {verdict} (dotfiles pin {want})")
    print(f"\nliteral rule matches the dotfiles pin: {count['literal']} of {len(truth)}")
    print(f"with tie-breaks:                       {count['tiebreak']} of {len(truth)}")
    json.dump(res, open(f"{D}/rfc_rule.json", "w"), indent=1, sort_keys=True)
