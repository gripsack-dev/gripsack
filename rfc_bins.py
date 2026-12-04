"""The archive-root and command rules of #320 on the real archives (listing only, nothing is extracted or run).

strip: one directory when the archive has exactly one at the top.
bin:   executables (ELF or #!) in bin/, else at the root, else in usr/bin/; a bare binary is one command named after the tool.
Compared with (a) the dotfiles' hand-written commands and (b) aqua registry `files`.
usage: rfc_bins.py DATA_DIR
"""
import json, sys, tarfile, zipfile, os, stat
D = sys.argv[1]
truth = json.load(open(f"{D}/truth.json")); aqua = json.load(open(f"{D}/aqua.json"))

def is_exec_magic(b): return b[:4] == b"\x7fELF" or b[:2] == b"#!"

def listing(path):
    """-> [(name, is_dir, mode, first4bytes, is_symlink)]"""
    out = []
    if path.endswith(".zip"):
        z = zipfile.ZipFile(path)
        for i in z.infolist():
            mode = (i.external_attr >> 16) & 0o7777
            head = b"" if i.is_dir() else z.open(i).read(4)
            out.append((i.filename.rstrip("/"), i.is_dir(), mode, head, stat.S_ISLNK(i.external_attr >> 16)))
    else:
        t = tarfile.open(path)
        for m in t:
            head = t.extractfile(m).read(4) if m.isreg() else b""
            out.append((m.name.lstrip("./").rstrip("/"), m.isdir(), m.mode, head, m.issym() or m.islnk()))
    return [e for e in out if e[0]]

def infer(name, path):
    if not any(path.endswith(x) for x in (".tar.gz", ".tar.xz", ".zip", ".tgz", ".tar.zst")):
        return 0, {name: os.path.basename(path)}, "bare"
    ents = listing(path)
    tops = {e[0].split("/")[0] for e in ents}
    topdirs = {t for t in tops if any(e[0].startswith(t + "/") or (e[0] == t and e[1]) for e in ents)}
    strip = 1 if len(tops) == 1 and tops == topdirs else 0
    rel = [(e[0].split("/", 1)[1] if strip else e[0], *e[1:]) for e in ents if not (strip and "/" not in e[0])]
    def execs(prefix):
        r = {}
        for n, isdir, mode, head, link in rel:
            if isdir: continue
            d, b = os.path.split(n)
            if d != prefix: continue
            if (mode & 0o111) and (is_exec_magic(head) or link): r[b] = n
        return r
    for prefix in ("bin", "", "usr/bin"):
        r = execs(prefix)
        if r: return strip, r, prefix or "root"
    return strip, {}, "none"

same = diff = 0
res = {}
for name in sorted(truth):
    v = truth[name]
    strip, bins, where = infer(name, f"{D}/dl/{name}/{v['asset']}")
    a = aqua[name].get("default")
    if a:
        afiles = {}
        for f in a["files"]:
            src = f["src"] or f["name"]
            afiles[f["name"]] = src
        root = v["asset"]
        for ext in (".tar.gz", ".tar.xz", ".zip"):
            if root.endswith(ext): root = root[: -len(ext)]
        astrip = 1 if all(s.startswith(root + "/") for s in afiles.values()) and a["format"] != "raw" else 0
        abins = {k: (s[len(root) + 1:] if astrip else s) for k, s in afiles.items()}
        if a["format"] == "raw": abins = {k: v["asset"] for k in afiles}
    else: astrip = abins = None
    t_ok = (strip == v["strip"] and bins == v["bin"])
    a_ok = None if abins is None else (abins == v["bin"])
    res[name] = {"rfc": {"strip": strip, "bin": bins, "from": where}, "aqua": {"strip": astrip, "bin": abins}, "truth": {"strip": v["strip"], "bin": v["bin"]}}
    print(f"{name:10} rfc={'SAME' if t_ok else 'DIFF'} aqua={'n/a ' if a_ok is None else 'SAME' if a_ok else 'DIFF'}  truth strip={v['strip']} bin={v['bin']}")
    if not t_ok: print(f"{'':10}   rfc : strip={strip} bin={bins} ({where})")
    if a_ok is False: print(f"{'':10}   aqua: strip={astrip} bin={abins}")
json.dump(res, open(f"{D}/rfc_bins.json", "w"), indent=1)
