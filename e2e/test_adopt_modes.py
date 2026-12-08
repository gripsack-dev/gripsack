"""First copy adoption: real filesystems, actual modes, no writes from plan (#710)."""
import os
import tempfile
from contextlib import nullcontext
from pathlib import Path
from stat import S_IMODE

import pytest

from conftest import grip
from homes import Dots, apply


# claim: DEP-12
@pytest.mark.parametrize('modeless', [False, True], ids=['keeps-mode', 'ignores-chmod'])
@pytest.mark.parametrize('takeover', [False, True], ids=['adopt', 'take-over'])
def test_copy_modes(sandbox, modeless, takeover):
    mount = os.environ.get('GRIPSACK_TEST_MODELESS_DIR')
    if modeless and not mount:
        pytest.skip('set GRIPSACK_TEST_MODELESS_DIR to a writable drvfs directory without metadata')
    root = tempfile.TemporaryDirectory(dir=mount) if modeless else nullcontext(sandbox / 'landing')
    with root as base:
        dest = Path(base)
        dest.mkdir(exist_ok=True)
        dots = Dots(sandbox, f'[files]\n"{dest}" = {{ copy = "payload" }}\n')
        files = []
        for executable in (False, True):
            for original in (0o777, 0o666, 0o664):
                name = f'{original:o}-{executable}'
                dots.write('payload/' + name, 'source\n', 0o755 if executable else 0o644)
                path = dest / name
                path.write_text('foreign\n' if takeover else 'source\n')
                path.chmod(original)
                before = S_IMODE(path.stat().st_mode)
                assert before == (0o777 if modeless else original), (path, oct(before))
                files.append((path, before, executable, path.stat().st_ino))
        plan = grip('plan')
        assert 'reads 0777; the entry wants 0644' in plan.stderr, plan.stderr
        assert 'keeps no permission bits' not in plan.stderr
        assert dots.current() is None
        for path, before, _, inode in files:
            assert (S_IMODE(path.stat().st_mode), path.stat().st_ino) == (before, inode)
        result = apply('--take-over') if takeover else apply()
        assert result.returncode == 0, result.stderr
        for path, _, executable, _ in files:
            assert path.read_text() == 'source\n', (path, result.stderr)
            assert S_IMODE(path.stat().st_mode) == (0o777 if modeless else 0o775 if executable else 0o664)
        assert dots.current() == 1
        again = apply()
        assert again.returncode == 0 and dots.generations() == [1], again.stderr
        if takeover:
            dots.manifest('[tools]\n')
            result = apply()
            assert result.returncode == 0, result.stderr
            for path, before, _, _ in files:
                assert path.read_text() == 'foreign\n'
                assert S_IMODE(path.stat().st_mode) == before


@pytest.mark.parametrize('modeless', [False, True], ids=['keeps-mode', 'ignores-chmod'])
def test_adopt_tree_without_changing_hardlink(sandbox, modeless):
    mount = os.environ.get('GRIPSACK_TEST_MODELESS_DIR')
    if modeless and not mount:
        pytest.skip('no drvfs without metadata supplied')
    with tempfile.TemporaryDirectory(dir=mount if modeless else sandbox) as directory:
        adopt_tree(sandbox, Path(directory), modeless)


def adopt_tree(sandbox, directory, modeless):
    tree = directory / 'skills'
    dots = Dots(sandbox, f'[files]\n"{tree}" = {{ copy = "payload" }}\n')
    tree.mkdir()
    for i in range(128):
        name = f'skill-{i}'
        dots.write('payload/' + name, name)
        path = tree / name
        path.write_text(name)
        path.chmod(0o777)
    sibling = directory / 'not-managed'
    os.link(tree / 'skill-0', sibling)
    result = apply()
    assert result.returncode == 0, result.stderr
    assert all(S_IMODE(p.stat().st_mode) == (0o777 if modeless else 0o664) for p in tree.iterdir())
    assert S_IMODE(sibling.stat().st_mode) == 0o777
    again = apply()
    assert again.returncode == 0 and dots.generations() == [1], again.stderr


def test_managed_edit_is_not_a_first_adoption(sandbox):
    dots = Dots(sandbox, '[files]\n"~/skills" = { copy = "payload" }\n')
    for name in ('edited', 'missing'):
        dots.write('payload/' + name, name)
    assert apply().returncode == 0
    edited = sandbox / 'skills/edited'
    edited.chmod(0o666)
    missing = sandbox / 'skills/missing'
    missing.unlink()
    # Repair uses a synthetic empty `from`, not an admission witness.
    again = apply()
    assert again.returncode == 0 and dots.generations() == [1], again.stderr
    assert S_IMODE(edited.stat().st_mode) == 0o666
    assert missing.read_text() == 'missing'


def test_adopt_private_copy(sandbox):
    dots = Dots(sandbox, '[files]\n"~/tool" = { copy = "source" }\n')
    dots.write('source', 'same', 0o755)
    dest = sandbox / 'tool'
    dest.write_text('same')
    dest.chmod(0o600)
    result = apply()
    assert result.returncode == 0, result.stderr
    assert S_IMODE(dest.stat().st_mode) == 0o700
    dest.write_text('changed after adoption')
    result = apply()
    assert dest.read_text() == 'changed after adoption', result.stderr
