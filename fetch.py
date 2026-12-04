"""Fetch what the comparison needs: each pinned release's asset list (GitHub API, via `gh`) and
the pinned asset itself, checked against the sha256 in truth.json.

usage: fetch.py DATA_DIR [--download]
"""
import concurrent.futures as cf, hashlib, json, os, subprocess, sys

D = sys.argv[1]
truth = json.load(open(f"{D}/truth.json"))
os.makedirs(f"{D}/assets", exist_ok=True)


def one(name):
    v = truth[name]
    r = subprocess.run(["gh", "api", f"repos/{v['repo']}/releases/tags/{v['tag']}"], capture_output=True, text=True, check=True)
    assets = [{"name": a["name"], "size": a["size"], "digest": a.get("digest")} for a in json.loads(r.stdout)["assets"]]
    json.dump({"repo": v["repo"], "tag": v["tag"], "assets": assets}, open(f"{D}/assets/{name}.json", "w"), indent=1)
    api = next(a["digest"] for a in assets if a["name"] == v["asset"])
    status = "api digest == lock sha256" if api == "sha256:" + v["sha256"] else f"API DIGEST DIFFERS: {api}"
    if "--download" in sys.argv:
        d = f"{D}/dl/{name}"
        os.makedirs(d, exist_ok=True)
        p = f"{d}/{v['asset']}"
        if not os.path.exists(p):
            url = f"https://github.com/{v['repo']}/releases/download/{v['tag']}/{v['asset']}"
            subprocess.run(["curl", "-sSL", "--fail", "-o", p, url], check=True)
        if hashlib.sha256(open(p, "rb").read()).hexdigest() != v["sha256"]:
            status += "; DOWNLOAD SHA MISMATCH"
    return name, len(assets), status


with cf.ThreadPoolExecutor(8) as ex:
    for name, n, status in ex.map(one, sorted(truth)):
        print(f"{name:10} {n:3} assets; {status}")
