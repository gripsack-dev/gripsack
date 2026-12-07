"""One-entry tree vectors and format-1 generation bytes (docs/spec/deploy.md)."""
import hashlib
import json
import os

from envs import tree_digest
from homes import Dots, apply


def test_link_identity_in_generation(sandbox):
    dots = Dots(sandbox, '[tools]\n[files]\n"~/.profile" = "block"\n')
    payload = 'same body\n'
    for name, mode in [('plain', 0o644), ('run', 0o755), ('.profile', 0o644)]:
        dots.write('home/' + name, payload, mode)
    (dots.root / 'home/alias').symlink_to('plain')
    made = apply()
    assert made.returncode == 0, made.stderr

    # Calculate from the format, not by reading an object name from grip.
    def field(data):
        return len(data).to_bytes(8, 'little') + data

    link_tree = hashlib.sha256(b'gripsack-tree-v1\0l' + field(b'alias') + field(b'plain')).hexdigest()
    slots = []
    for name in ['.profile', 'alias', 'plain', 'run']:
        executable = name == 'run'
        tree = link_tree if name == 'alias' else tree_digest({name: (payload.encode(), executable)})
        block = name == '.profile'
        source = f'private/{tree}/{name}' if block else str(dots.state / 'store' / tree / name)
        if not block:
            assert os.readlink(dots.state / 'current/home' / name) == source
        slots.append(dict(destination='~/' + name, mode='block' if block else 'link',
                          object=hashlib.sha256(b'same body').hexdigest() if block else tree,
                          exec=executable, private=False, command=False, source=source))
    generation = dict(format=1, env=None, mirrors=[], tools=[], vars=[], hooks=[], slots=slots)
    assert (dots.state / 'current/manifest').read_bytes() == (json.dumps(generation, indent=2) + '\n').encode()
