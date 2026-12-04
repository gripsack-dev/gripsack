"""Seeded random sample of aqua github_release packages; fetch each latest release's asset list."""
import yaml, random, json, subprocess, sys, os, concurrent.futures as cf
REG, OUT, N = sys.argv[1], sys.argv[2], int(sys.argv[3])
d = yaml.load(open(REG), Loader=yaml.CSafeLoader)
pk = [p for p in d["packages"] if p.get("type") == "github_release" and p.get("repo_owner") and not p.get("name")]
random.Random(492).shuffle(pk)
pk = pk[:N]
def get(p):
    repo = f"{p['repo_owner']}/{p['repo_name']}"
    r = subprocess.run(["gh", "api", f"repos/{repo}/releases/latest"], capture_output=True, text=True)
    if r.returncode: return repo, None
    j = json.loads(r.stdout)
    return repo, {"repo": repo, "tag": j["tag_name"], "assets": [{"name": a["name"]} for a in j["assets"]]}
truth = {}
with cf.ThreadPoolExecutor(8) as ex:
    for repo, v in ex.map(get, pk):
        if not v or not v["assets"]: continue
        key = repo.replace("/", "__")
        json.dump(v, open(f"{OUT}/assets/{key}.json", "w"))
        truth[key] = {"repo": repo, "tag": v["tag"]}
json.dump(truth, open(f"{OUT}/truth.json", "w"), indent=1, sort_keys=True)
print("sampled", len(pk), "usable (has a latest release with assets):", len(truth))
