"""Ground truth: what the owner's dotfiles pin today (gripsack.lock + profiles/tools.ts)."""
import json, re, sys
lock = json.load(open(sys.argv[1]))
tools_ts = open(sys.argv[2]).read() + open(sys.argv[3]).read()
out = {}
for pin in lock["resolutions"]["linux-x86_64"]["pins"]:
    src = pin.get("source", {}).get("fetch", {})
    if src.get("kind") != "github_release":
        continue
    r = pin["resolved"]
    name = pin["output"]
    out[name] = {"repo": src["repo"], "tag": r["version"], "asset": r["url"].rsplit("/", 1)[1], "sha256": r["sha256"]}
# commands + wrapped from tools.ts
for m in re.finditer(r'release\("([^"]+)",\s*\{(.*?)\n  \}\),', tools_ts, re.S):
    name, body = m.group(1), m.group(2)
    cm = re.search(r'commands:\s*\{([^}]*)\}', body)
    cmds = dict(re.findall(r'"?([\w-]+)"?:\s*"([^"]+)"', cm.group(1))) if cm else {}
    out[name]["bin"] = cmds
    out[name]["strip"] = 1 if "wrapped: true" in body else 0
out.setdefault("flyline", {}).update({"bin": {}, "strip": 0})
json.dump(out, open(sys.argv[4], "w"), indent=1, sort_keys=True)
print(len(out), "release tools")
