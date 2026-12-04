import json, sys, collections, itertools, random
sys.path.insert(0, __file__.rsplit('/',1)[0])
from spec_select import select, classify, beats
from rfc_rule import literal, tiebreak
D = sys.argv[1]
truth = json.load(open(f"{D}/truth.json")); aqua = json.load(open(f"{D}/aqua.json"))
cat = collections.Counter(); same = 0; asym = 0; perm = 0; trans = 0
for k in sorted(truth):
    names = [a["name"] for a in json.load(open(f"{D}/assets/{k}.json"))["assets"]]
    pick, rest = select(names)
    _, lit = literal(names); tb = tiebreak(lit); py = tb[0] if len(tb) == 1 else None
    same += pick == py
    a = (aqua.get(k) or {}).get("default") or {}
    aq = a.get("asset")
    cat["pick" if pick else ("refuse" if rest else "none")] += 1
    if aq and aq in names: cat["agree-aqua" if pick == aq else "differ-aqua"] += 1
    c = [f for f in map(classify, names) if f["linux"] and f["x64"] and not f["junk"]]
    for x, y in itertools.permutations(c, 2):
        if beats(x, y, "musl") and beats(y, x, "musl"): asym += 1
    for x, y, z in itertools.permutations(c, 3):
        if beats(x, y, "musl") and beats(y, z, "musl") and not beats(x, z, "musl"): trans += 1
    for _ in range(5):
        sh = names[:]; random.shuffle(sh)
        if select(sh)[0] != pick: perm += 1
    for pref in ("gnu",):
        p2, _ = select(names, pref)
        if p2 and any(f["libc"] == pref for f in c) and classify(p2)["libc"] != pref: print("LIBC VIOLATION", k)
print("same as regex rule:", same, "of", len(truth), dict(cat), "asym violations", asym, "trans violations", trans, "perm violations", perm)
