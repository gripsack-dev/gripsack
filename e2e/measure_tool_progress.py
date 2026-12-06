"""Offline serial baseline for #635/#637. Run with GRIPSACK_BIN=/absolute/path/to/grip.

Times include starting grip and syncing files. A cold apply gets the same lock
as the warm-store first apply, but an independent home, state and destinations.

Reference (WSL2 Linux, /tmp on the distro filesystem, Rust 1.98.0 dev build,
2026-12-06). Median of three runs at 1a0ae659, without instrumentation:
670.3 ms cold lock (16 requests), 788.6 ms warm-store first apply (0),
11.4 ms unchanged apply (0), 1070.4 ms empty-store first apply (8).
With #636, use --phases to separate tool time from home deployment time;
the first apply with a filled store had a median 691.5 ms in deploy alone.
These are controlled latency fixtures, not estimates for a production proxy.
"""
import argparse
import os
import re
from collections import Counter
import shutil
import time
from pathlib import Path
from tempfile import TemporaryDirectory

from github import API, Github, Release
from homes import Dots


def measure(root, phases=False):
    site = Github(root / 'github')
    # Accept all eight concurrent TLS handshakes without a listen-queue retry.
    site.server.socket.listen(32)
    names = [f'tool{i}' for i in range(8)]
    manifest = '[tools]\n' + ''.join(f'{n}="github:acme/{n}"\n' for n in names)
    answer = site.answer

    def delayed(host, path, accept):
        time.sleep(.040 if host == API else .020)
        return answer(host, path, accept)

    def workspace(name):
        home = root / name
        home.mkdir()
        os.environ.update(HOME=str(home), GRIPSACK_HOME=str(home / '.local/share/gripsack'))
        dots = Dots(home, manifest)
        for j in range(48):
            dots.write(f'home/.config/app/f{j:03}', f'file {j}\n')
        return dots

    def run(dots, label, *args):
        before = len(site.requests)
        start = time.perf_counter()
        result = site.run(*(['--verbose'] if phases else []), *args, cwd=dots.root)
        elapsed = time.perf_counter() - start
        assert result.returncode == 0, result.stderr
        print(f'{label}: {elapsed * 1000:.1f} ms, {len(site.requests)-before} requests', flush=True)
        if phases:
            totals = Counter()
            for phase, ms in re.findall(r'Timing \S+: (\w+) (\d+\.\d+) ms', result.stderr):
                totals[phase] += float(ms)
            print('  ' + ', '.join(f'{key} {ms:.1f} ms' for key, ms in totals.items()))

    try:
        for name in names:
            site.publish(Release(f'acme/{name}', name, '1.0.0'))
        site.answer = delayed
        for i in range(3):
            warm = workspace(f'warm{i}')
            run(warm, 'cold lock', 'lock')
            run(warm, 'warm-store first apply', '--locked', 'apply')
            run(warm, 'unchanged apply', '--locked', 'apply')
            cold = workspace(f'cold{i}')
            shutil.copyfile(warm.root / 'gripsack.lock', cold.root / 'gripsack.lock')
            run(cold, 'empty-store first apply', '--locked', 'apply')
    finally:
        site.stop()


if __name__ == '__main__':
    os.environ.pop('XDG_CONFIG_HOME', None)
    os.environ.pop('XDG_DATA_HOME', None)
    with TemporaryDirectory() as temp:
        parser = argparse.ArgumentParser(description=__doc__)
        parser.add_argument('--phases', action='store_true', help='sum the verbose phase durations')
        measure(Path(temp), parser.parse_args().phases)
