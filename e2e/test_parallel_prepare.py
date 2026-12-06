"""Cold apply under the shared store lock, with two independent tool downloads."""
import fcntl
import threading

from github import WEB, Github, Release
from homes import Dots


# claim: ENV-13
def test_overlap_without_out_of_order_publication(sandbox):
    dots = Dots(sandbox, '[tools]\nalpha="github:acme/alpha"\nbeta="github:acme/beta"\n')
    site = Github(sandbox / 'github')
    try:
        releases = [site.publish(Release(f'acme/{n}', n, '1.0.0')) for n in ('alpha', 'beta')]
        # Make the lock in another store; apply starts from no objects or roots.
        locked = site.run('lock', cwd=dots.root, env={'GRIPSACK_HOME': str(sandbox / 'lock-state')})
        assert locked.returncode == 0, locked.stderr
        answer = site.answer
        both = threading.Barrier(2)
        overlapped = []

        def gated(host, path, accept):
            if host == WEB:
                # While both downloads are pending, GC cannot take the store
                # lock exclusively. A serial implementation breaks the barrier.
                with (dots.state / 'locks/store').open('rb') as lock:
                    try:
                        fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
                    except BlockingIOError:
                        try:
                            both.wait(timeout=4)
                            overlapped.append(path)
                        except threading.BrokenBarrierError:
                            pass
                if path.endswith(releases[0].asset):
                    return b'not the locked bytes'
            return answer(host, path, accept)

        site.answer = gated
        refused = site.run('--locked', 'apply', cwd=dots.root)
        assert refused.returncode != 0 and '`alpha` was not fetched' in refused.stderr, refused.stderr
        assert sorted(p.rsplit('/', 1)[-1] for p in overlapped) == [r.asset for r in releases]
        assert all(not (dots.state / 'store' / r.tree).exists() for r in releases)
        assert not any((dots.state / 'staging').iterdir())
        assert not any((dots.state / 'roots/projects').iterdir())
        assert dots.current() is None

        # The same lock retries cleanly; both deployed links reach the locked bytes.
        site.answer = answer
        applied = site.run('--locked', 'apply', cwd=dots.root)
        assert applied.returncode == 0, applied.stderr
        for release in releases:
            assert (sandbox / '.local/bin' / release.name).read_bytes() == release.program
    finally:
        site.stop()


# claim: ENV-13
def test_apply_uses_tool_order_with_both_response_orders(sandbox, monkeypatch):
    names = ["alpha", "beta"]
    manifest = '[tools]\n' + "".join(f'{name}="github:acme/{name}"\n' for name in names)
    site = Github(sandbox / "github")
    try:
        releases = [site.publish(Release(f"acme/{n}", n, "1.0.0")) for n in names]
        seed = sandbox / "seed"
        seed.mkdir()
        (seed / "gripsack.toml").write_text(manifest)
        made = site.run("lock", cwd=seed)
        assert made.returncode == 0, made.stderr
        locked = (seed / "gripsack.lock").read_bytes()
        handler = site.server.RequestHandlerClass
        send = handler._send
        for run, order in enumerate([names, names[::-1]]):
            home = sandbox / f"home-{run}"
            home.mkdir()
            monkeypatch.setenv("HOME", str(home))
            monkeypatch.setenv("GRIPSACK_HOME", str(home / ".local/share/gripsack"))
            dots = Dots(home, manifest)
            (dots.root / "gripsack.lock").write_bytes(locked)
            cv = threading.Condition()
            sent = []

            def ordered_send(request, *args, **kwargs):
                asset = request.path.rsplit("/", 1)[-1]
                name = next((r.name for r in releases if r.asset == asset), None)
                if name is None:
                    return send(request, *args, **kwargs)
                with cv:
                    assert cv.wait_for(lambda: name == order[len(sent)], timeout=5)
                    result = send(request, *args, **kwargs)
                    sent.append(name)
                    cv.notify_all()
                    return result

            monkeypatch.setattr(handler, "_send", ordered_send)
            done = site.run("--locked", "apply", cwd=dots.root)
            assert done.returncode == 0, done.stderr
            assert sent == order
            assert [line.split()[1] for line in done.stderr.splitlines()
                    if line.strip().startswith("Ready ")] == names
            assert (dots.root / "gripsack.lock").read_bytes() == locked
            for r in releases:
                assert (home / ".local/bin" / r.name).read_bytes() == r.program
    finally:
        site.stop()
