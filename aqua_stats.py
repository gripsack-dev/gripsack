import yaml, sys, re, collections, json
d = yaml.load(open(sys.argv[1]), Loader=yaml.CSafeLoader)
pk = d["packages"]; print("packages:", len(pk))
c = collections.Counter(p.get("type", "?") for p in pk); print("types:", c.most_common())
def walk(p):
    yield p
    for vo in p.get("version_overrides", []) or []:
        yield vo
        for o in vo.get("overrides", []) or []: yield o
    for o in p.get("overrides", []) or []: yield o
feat = collections.Counter(); funcs = collections.Counter(); exprs = collections.Counter(); keys = collections.Counter()
linux_amd64 = 0
for p in pk:
    seen = set()
    for n in walk(p):
        for k in n: keys[k] += 1
        for k in ("checksum", "cosign", "slsa_provenance", "github_artifact_attestations", "minisign"):
            if n.get(k) and (not isinstance(n[k], dict) or n[k].get("enabled", True) is not False): seen.add(k)
        for k in ("asset", "url"):
            for f in re.findall(r"\{\{\s*([a-zA-Z]+)\s", str(n.get(k, ""))): funcs[f] += 1
        for f in n.get("files", []) or []:
            for fn in re.findall(r"\{\{\s*([a-zA-Z]+)\s", str(f.get("src", ""))): funcs[fn] += 1
        vc = n.get("version_constraint")
        if vc: exprs[re.sub(r'"[^"]*"', '""', str(vc))] += 1
    for k in seen: feat[k] += 1
    if p.get("aliases"): feat["aliases"] += 1
    if p.get("search_words"): feat["search_words"] += 1
print("packages with verification metadata:", dict(feat))
print("template functions:", funcs.most_common())
print("version_constraint shapes:", exprs.most_common(12))
print("distinct keys:", len(keys), sorted(keys, key=keys.get, reverse=True))
