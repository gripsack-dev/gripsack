"""Long-tail check: the #320 rule with tie-breaks against the aqua registry's curated answer, on a
seeded random sample of aqua github_release packages (latest release, linux/amd64).

usage: sample_compare.py DATA_DIR/sample   (needs truth.json, aqua.json, assets/*.json there)
"""
import collections, json, re, sys
from rfc_rule import literal, tiebreak

D = sys.argv[1]
truth = json.load(open(f"{D}/truth.json"))
aqua = json.load(open(f"{D}/aqua.json"))
cat = collections.Counter()
ex = collections.defaultdict(list)
nolibc = lambda s: re.sub(r"(?i)musl|gnu|glibc|static", "", s)
for k, t in sorted(truth.items()):
    names = [a["name"] for a in json.load(open(f"{D}/assets/{k}.json"))["assets"]]
    a = aqua[k].get("default") or {}
    aq = a.get("asset")
    envs = a.get("supported_envs") or []
    linux_ok = (not envs) or any(e in ("linux", "linux/amd64", "amd64", "all") for e in envs)
    aq_ok = bool(aq) and aq in names and linux_ok and not a.get("no_asset") and not a.get("error_message")
    stage1, lit = literal(names)
    ours = tiebreak(lit)
    ours1 = ours[0] if len(ours) == 1 else None
    if not aq_ok and not stage1:
        c = "neither: no linux x86_64 asset"
    elif not aq_ok:
        c = "aqua names an asset the release does not have; ours " + ("picks" if ours1 else "refuses")
    elif ours1 == aq:
        c = "agree"
    elif ours1:
        c = "differ: libc only" if nolibc(ours1) == nolibc(aq) else "differ: other"
    elif ours:
        c = "ours refuses (ambiguous), aqua picks"
    else:
        c = "ours finds none, aqua picks"
    cat[c] += 1
    if c != "agree" and len(ex[c]) < 8:
        ex[c].append((t["repo"], t["tag"], aq, (ours or stage1)[:6]))
n = sum(cat.values())
for c, v in cat.most_common():
    print(f"{v:4} {100 * v / n:5.1f}%  {c}")
for c, rows in ex.items():
    print("\n##", c)
    for r in rows:
        print("   ", r)
json.dump({"n": n, "categories": dict(cat), "examples": ex}, open(f"{D}/compare.json", "w"), indent=1)
