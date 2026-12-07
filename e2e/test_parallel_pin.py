"""Lock pins against the real binary: completion order is not lock order."""
import threading

import pytest
from github import Github, Release


@pytest.fixture
def github(tmp_path):
    site = Github(tmp_path / 'github')
    try:
        yield site
    finally:
        site.stop()


def seed(directory, github):
    directory.mkdir()
    base = '[tools]\nkept = "github:acme/kept"\n'
    manifest = directory / 'gripsack.toml'
    manifest.write_text(base)
    github.publish(Release('acme/kept', 'kept', '1.0.0'))
    made = github.run('lock', cwd=directory)
    assert made.returncode == 0, made.stderr
    lock = directory / 'gripsack.lock'
    before = lock.read_bytes().replace(b'name = "kept"', b'name = "kept" # preserve raw block')
    lock.write_bytes(before)
    return manifest, lock, base, before


def force_order(monkeypatch, github, releases, order):
    """All assets must be in flight before any bytes are released."""
    handler = github.server.RequestHandlerClass
    send = handler._send
    by_asset = {r.asset: r.name for r in releases}
    condition = threading.Condition()
    arrived, sent = set(), []

    def ordered(request, *args, **kwargs):
        name = by_asset.get(request.path.rsplit('/', 1)[-1])
        if name is None:
            return send(request, *args, **kwargs)
        with condition:
            arrived.add(name)
            condition.notify_all()
            assert condition.wait_for(lambda: len(arrived) == len(order) and
                                      order[len(sent)] == name, timeout=5)
            result = send(request, *args, **kwargs)
            sent.append(name)
            condition.notify_all()
            return result

    monkeypatch.setattr(handler, '_send', ordered)
    return sent


# claim: LOCK-6
# claim: LOCK-7
def test_pin_completion_permutations_and_settled_control(sandbox, github, monkeypatch):
    directory = sandbox / 'workspace'
    manifest, lock, base, before = seed(directory, github)
    names = ['alpha', 'beta']
    releases = [github.publish(Release(f'acme/{n}', n, '1.0.0')) for n in names]
    manifest.write_text(base + ''.join(f'{n}="github:acme/{n}"\n' for n in reversed(names)))
    outcomes = []
    for i, order in enumerate((names, names[::-1])):
        env = {'GRIPSACK_HOME': str(sandbox / f'state-{i}')}
        lock.write_bytes(before)
        with monkeypatch.context() as patch:
            sent = force_order(patch, github, releases, order)
            made = github.run('lock', cwd=directory, env=env)
        assert made.returncode == 0, made.stderr
        assert sent == order
        text = lock.read_bytes()
        assert before.split(b'[[tool]]', 1)[1].rstrip() in text
        assert [s.split()[1] for s in made.stderr.splitlines()] == names
        outcomes.append((text, made.stderr))
        requests = len(github.requests)
        settled = github.run('lock', '--verbose', cwd=directory, env=env)
        assert settled.returncode == 0 and 'Timing' not in settled.stderr, settled.stderr
        assert len(github.requests) == requests and lock.read_bytes() == text
    assert outcomes[0] == outcomes[1]


# claim: LOCK-18
def test_later_staged_success_is_discarded_but_later_errors_are_reported(sandbox, github, monkeypatch):
    directory = sandbox / 'workspace'
    manifest, lock, base, before = seed(directory, github)
    names = ['alpha', 'beta', 'gamma']
    releases = [github.publish(Release(f'acme/{n}', n, '1.0.0')) for n in names]
    # Bytes disagree with GitHub's advertised digest. Beta is fully valid.
    for r in (releases[0], releases[2]):
        r.archive = b'not the advertised release'
    manifest.write_text(base + ''.join(f'{n}="github:acme/{n}"\n' for n in names))
    state = sandbox / 'empty-state'
    with monkeypatch.context() as patch:
        sent = force_order(patch, github, releases, names)
        failed = github.run('--verbose', 'lock', cwd=directory, env={'GRIPSACK_HOME':str(state)})
    assert failed.returncode == 2 and sent == names, failed.stderr
    assert [s.split('`')[1] for s in failed.stderr.splitlines() if s.startswith('error[')] == ['alpha', 'gamma']
    assert 'Timing beta: unpack' in failed.stderr and 'Locked beta' not in failed.stderr
    assert lock.read_bytes() == before and not (directory / 'gripsack.lock.tmp').exists()
    assert not list((state / 'staging').iterdir()) and not list((state / 'store').iterdir())
