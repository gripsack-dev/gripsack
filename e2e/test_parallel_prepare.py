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
