"""Compare cold lock / empty-store sync on the two survey listener configurations.

TMPDIR=/path/on/ext4 python3 scripts/bench_listener.py /path/to/serial /path/to/candidate
One JSON row per invocation. Use the same binaries in both cases; rotate the
first binary each round. Every process gets fresh state, except the settled
lock control, which uses the cold lock's state and must make no requests.
"""
import argparse
from collections import Counter
import hashlib
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import time

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / 'e2e'))
from github import API, WEB, Github, Release


def trial(forge, binary, root, manifest, case, rep, reference):
    repo = root / 'workspace'
    repo.mkdir()
    (repo / 'gripsack.toml').write_text(manifest)
    env = forge.environment({'HOME': str(root), 'GRIPSACK_HOME': str(root / 'state'),
                             'XDG_CACHE_HOME': str(root / 'cache'), 'XDG_CONFIG_HOME': str(root / 'config')})
    for command, expected in [(['--verbose', 'lock'], {API: 8, WEB: 8}),
                              (['lock'], {}), (['--locked', 'sync'], {WEB: 8})]:
        if command[-1] == 'sync':
            env['GRIPSACK_HOME'] = str(root / 'empty-store')
        requests, tunnels = len(forge.requests), len(forge.tunnels)
        start = time.monotonic()
        result = subprocess.run([binary, *command], cwd=repo, env=env, capture_output=True,
                                text=True, timeout=60)
        wall_ms = round((time.monotonic() - start) * 1000)
        if result.returncode:
            raise RuntimeError(result.stderr)
        hosts = Counter(host for host, *_ in forge.requests[requests:])
        if hosts != expected:
            raise ValueError(f'{case} {binary} {command}: unexpected requests: {hosts}')
        lock = (repo / 'gripsack.lock').read_bytes()
        if reference is not None and lock != reference:
            raise ValueError(f'{case} {binary} {command}: lock bytes changed')
        reference = lock
        print(json.dumps(dict(case=case, rep=rep, binary=str(binary), command=command,
                              ms=wall_ms, requests=hosts, tunnels=len(forge.tunnels)-tunnels,
                              sha256=hashlib.sha256(lock).hexdigest())), flush=True)
    return reference


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('binaries', type=Path, nargs='+')
    parser.add_argument('--runs', type=int, default=5)
    args = parser.parse_args()
    if args.runs < 1:
        parser.error('--runs must be positive')
    binaries = [path.resolve(strict=True) for path in args.binaries]
    reference = None
    with tempfile.TemporaryDirectory() as temporary:
        root = Path(temporary)
        for case in ('default', 'wide'):
            forge = Github(root / case)
            try:
                # Pin the survey's Python 3.13 default HTTPS queue (5) even
                # under newer interpreters. Leave CONNECT at its default.
                forge.server.socket.listen(5 if case == 'default' else 128)
                if case == 'wide':
                    forge.proxy.listen(128)
                handler = forge.server.RequestHandlerClass
                handler.protocol_version = 'HTTP/1.1'
                handler.disable_nagle_algorithm = True
                forge.server.socket.context.set_alpn_protocols(['http/1.1'])
                get = handler.do_GET

                def delayed(self):
                    time.sleep(0.050)
                    get(self)

                handler.do_GET = delayed
                releases = [forge.publish(Release(f's/t{i:02}', f't{i:02}', '1.0')) for i in range(8)]
                manifest = '[tools]\n' + ''.join(f'{r.name}="github:{r.repo}"\n' for r in releases)
                for rep in range(args.runs):
                    offset = rep % len(binaries)
                    for binary in binaries[offset:] + binaries[:offset]:
                        with tempfile.TemporaryDirectory(dir=root) as home:
                            reference = trial(forge, binary, Path(home), manifest, case, rep+1, reference)
            finally:
                forge.stop()


if __name__ == '__main__':
    main()
