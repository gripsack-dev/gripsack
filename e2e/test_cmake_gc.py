"""A configured CMake build after `update gcc` and immediate `gc` (#689)."""
import json
import os
import shlex
import shutil
import subprocess
from pathlib import Path

import pytest

from conda import HELPER, Channel, Package, prefix_digest
from envs import ReleaseHost, run


@pytest.mark.parametrize('canonical', [False, True], ids=['PATH', 'resolved-CXX'])
def test_cached_compiler_after_update_and_gc(sandbox, monkeypatch, canonical):
    cxx = shutil.which('g++')
    if not (cxx and shutil.which('cmake') and shutil.which('ninja') and Path(HELPER).exists()):
        pytest.skip('requires cmake, ninja, g++, and the real Conda helper')
    monkeypatch.delenv('CXX', raising=False)
    work = sandbox / 'app'
    work.mkdir()
    build = work / 'build'
    source = work / 'main.cpp'
    source.write_text('int main() { return 0; }\n')
    (work / 'CMakeLists.txt').write_text('cmake_minimum_required(VERSION 3.20)\n'
                                        'project(demo LANGUAGES CXX)\nadd_executable(demo main.cpp)\n')
    host = ReleaseHost(sandbox / 'channel')
    try:
        def serve(version):
            driver = f'#!/bin/sh\n# fixture release {version}\nexec {shlex.quote(cxx)} "$@"\n'
            return Channel(host, [Package('gcc', version, {'bin/c++': (driver.encode(), 0o755)})])

        def grip(*args):
            result = run(*args, cwd=work, host=host, env={'GRIPSACK_CONDA_HELPER': HELPER})
            assert result.returncode == 0, (args, result.stdout, result.stderr)
            return result

        first = serve('1.0')
        (work / 'gripsack.toml').write_text('[tools]\n'
            f'gcc = {{ conda = "gcc", channels = ["{first.url}"], bin = ["c++"] }}\n')
        grip('lock')
        command = ['cmake', '-S', '.', '-B', 'build', '-G', 'Ninja', '-DCMAKE_EXPORT_COMPILE_COMMANDS=ON']
        if canonical:
            # Also cover a toolchain that explicitly stores the resolved path, not the PATH spelling.
            command = ['sh', '-c', 'export CXX="$(readlink -f "$(command -v c++)")"; exec "$@"', 'sh', *command]
        grip('run', '--', *command)
        def build_it():
            grip('run', '--', 'cmake', '--build', 'build', '--verbose')

        build_it()
        state = Path(os.environ['GRIPSACK_HOME'])
        prefix = state / 'store' / prefix_digest([first.sha256('gcc')])
        cache = (build / 'CMakeCache.txt').read_text().splitlines()
        compiler = Path(next(x.split('=', 1)[1] for x in cache if x.startswith('CMAKE_CXX_COMPILER:FILEPATH=')))
        entry, = json.loads((build / 'compile_commands.json').read_text())
        assert shlex.split(entry['command'])[0] == str(compiler)
        assert compiler.resolve(strict=True) == prefix / 'bin/c++'
        if canonical:
            assert compiler == prefix / 'bin/c++'
        roots = state / 'roots/projects'
        root, = roots.iterdir()
        previous = root.read_bytes()
        assert prefix.name.encode() in previous.splitlines()
        second = serve('2.0')
        grip('update', 'gcc')
        lock = (work / 'gripsack.lock').read_text()
        assert second.sha256('gcc') in lock and first.sha256('gcc') not in lock
        root_after_update = root.read_bytes()
        grip('gc')
        survived = compiler.exists() and (prefix / 'bin/c++').exists()
        source.write_text('int main() { return 23; }\n')  # force recompilation, not a no-op build
        build_it()
        assert subprocess.run([build / 'demo']).returncode == 23
        print('compiler:', compiler, '->', prefix / 'bin/c++',
              'root unchanged at update:', previous == root_after_update,
              'compiler present after gc:', survived,
              'root replaced by subsequent run:', root.read_bytes() != previous)
    finally:
        host.stop()
