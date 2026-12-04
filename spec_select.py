"""The selection rule of docs/spec/select.md (PR #496): classify by tokens, admit candidates, pick the
candidate that beats every other under a strict partial order, otherwise refuse.

usage: spec_select.py DATA_DIR      (compares with truth.json and with rfc_rule.py)
       spec_check.py  DATA_DIR      (also checks asymmetry, transitivity and order independence)
"""
import json, sys, re, collections
sys.path.insert(0, __file__.rsplit('/',1)[0])
from rfc_rule import literal, tiebreak

EXT_JUNK = set("sha256 sha256sum sha512 sha512sum sha1 md5 sig asc pem crt cert minisig sbom spdx cdx intoto jsonl json txt deb rpm apk appimage zsync msi exe dmg pkg".split())
WORD_JUNK = set("sbom debug debuginfo dbg dsym".split())
PLATFORM = set("linux unknown x86 64 amd64 x64 musl gnu glibc static pc".split())
FORMATS = [(("tar","gz"),0),(("tgz",),0),(("tar","xz"),1),(("txz",),1),(("tar","zst"),2),(("tar","bz2"),3),(("tbz",),3),(("tbz2",),3),(("zip",),4)]
BARE = 5

def tokens(name):
    return re.findall(r"[a-z0-9]+", name.lower())

def versionish(t):
    return t[0].isdigit() or (t[0] == "v" and len(t) > 1 and t[1].isdigit())

def classify(name):
    t = tokens(name)
    fmt, body = BARE, t
    for suf, rank in FORMATS:
        if len(t) > len(suf) and tuple(t[-len(suf):]) == suf:
            fmt, body = rank, t[:-len(suf)]
            break
    junk = (fmt == BARE and bool(t) and t[-1] in EXT_JUNK) or any(w in WORD_JUNK for w in body) or (fmt != BARE and body and body[-1] == "pkg")
    linux = "linux" in body and "android" not in body
    x64 = "amd64" in body or "x64" in body or any(body[i] == "x86" and body[i+1] == "64" for i in range(len(body)-1))
    libc = "musl" if ("musl" in body or "static" in body) else ("gnu" if ("gnu" in body or "glibc" in body) else None)
    words = frozenset(w for w in body if w not in PLATFORM and not versionish(w))
    return dict(name=name, fmt=fmt, body=tuple(body), junk=junk, linux=linux, x64=x64, libc=libc, words=words)

def key(f, pref):
    return (0 if f["libc"] == pref else 1, 0 if f["fmt"] != BARE else 1)

def beats(a, b, pref):
    ka, kb = key(a, pref), key(b, pref)
    if ka != kb: return ka < kb
    if a["body"] == b["body"] and a["fmt"] < b["fmt"]: return True
    return a["words"] < b["words"]

def select(names, pref="musl"):
    c = [f for f in map(classify, names) if f["linux"] and f["x64"] and not f["junk"]]
    win = [a for a in c if all(beats(a, b, pref) for b in c if b is not a)]
    if len(win) == 1: return win[0]["name"], [f["name"] for f in c]
    unbeaten = [a["name"] for a in c if not any(beats(b, a, pref) for b in c if b is not a)]
    return None, unbeaten

if __name__ == "__main__":
    D = sys.argv[1]
    truth = json.load(open(f"{D}/truth.json"))
    ok = 0
    for name in sorted(truth):
        names = [a["name"] for a in json.load(open(f"{D}/assets/{name}.json"))["assets"]]
        want = truth[name].get("asset")
        pick, rest = select(names)
        _, lit = literal(names); tb = tiebreak(lit); py = tb[0] if len(tb) == 1 else None
        if want is not None:
            ok += pick == want
            if pick != want: print(f"TRUTH-DIFF {name}: pick={pick} want={want} rest={rest[:6]}")
        if pick != py: print(f"PY-DIFF {name}: new={pick} py={py} new_rest={rest[:5]} py_rest={tb[:5]}")
    print("matches truth:", ok, "of", len(truth))
