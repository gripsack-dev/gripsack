"""The CMake build and language server across a project-root replacement (docs/spec/gc.md, #689)."""
import json
import os
import shlex
import shutil
import subprocess
from pathlib import Path

import pytest

from conda import HELPER, Channel, Package, prefix_digest
from envs import ReleaseHost, run


@pytest.mark.parametrize('reload', [False, True], ids=['immediate-gc', 'direnv-reload'])
@pytest.mark.parametrize('canonical', [False, True], ids=['PATH', 'resolved-CXX'])
def test_cached_compiler_after_update_and_gc(sandbox, monkeypatch, canonical, reload):
    cxx = shutil.which('g++')
    if not all((cxx, shutil.which('cmake'), shutil.which('ninja'), shutil.which('clangd'), Path(HELPER).exists())):
        if os.environ.get('GRIPSACK_E2E_IN_DOCKER'):
            pytest.fail('CMake compiler fixture dependencies missing in the e2e image')
        pytest.skip('requires cmake, ninja, g++, clangd, and the real Conda helper')
    monkeypatch.delenv('CXX', raising=False)
    work = sandbox / 'app'
    work.mkdir()
    build = work / 'build'
    source = work / 'main.cpp'
    program = '#include <fixture-sdk.hpp>\nint main() { return CODE; }\n'
    source.write_text(program.replace('CODE', 'fixture_code'))
    (work / 'CMakeLists.txt').write_text('cmake_minimum_required(VERSION 3.20)\n'
                                        'project(demo LANGUAGES CXX)\nadd_executable(demo main.cpp)\n')
    host = ReleaseHost(sandbox / 'channel')
    try:
        def serve(version):
            driver = ('#!/bin/sh\nself=$(readlink -f "$0")\n'
                      f'exec {shlex.quote(cxx)} -isystem "${{self%/bin/c++}}/include" "$@"\n')
            return Channel(host, [Package('gcc', version, {
                'bin/c++': (driver.encode(), 0o755), 'include/fixture-sdk.hpp': (b'constexpr int fixture_code = 0;\n', 0o644)})])

        def grip(*args):
            result = run(*args, cwd=work, host=host, env={'GRIPSACK_CONDA_HELPER': HELPER})
            assert result.returncode == 0, (args, result.stdout, result.stderr)
            return result

        first = serve('1.0')
        (work / 'gripsack.toml').write_text('[tools]\n'
            f'gcc = {{ conda = "gcc", channels = ["{first.url}"], bin = ["c++"] }}\n[environments.ci]\n')
        grip('lock')
        command = ['cmake', '-S', '.', '-B', 'build', '-G', 'Ninja', '-DCMAKE_EXPORT_COMPILE_COMMANDS=ON']
        if canonical:
            # Also cover a toolchain that explicitly stores the resolved path, not the PATH spelling.
            command = ['sh', '-c', 'export CXX="$(readlink -f "$(command -v c++)")"; exec "$@"', 'sh', *command]
        grip('run', '--', *command)
        build_args = ('run', '--', 'cmake', '--build', 'build', '--verbose')
        grip(*build_args)
        state = Path(os.environ['GRIPSACK_HOME'])
        prefix = state / 'store' / prefix_digest([first.sha256('gcc')])
        cache = (build / 'CMakeCache.txt').read_text().splitlines()
        compiler = Path(next(x.split('=', 1)[1] for x in cache if x.startswith('CMAKE_CXX_COMPILER:FILEPATH=')))
        entry, = json.loads((build / 'compile_commands.json').read_text())
        assert shlex.split(entry['command'])[0] == str(compiler)
        assert compiler.resolve(strict=True) == prefix / 'bin/c++'
        if canonical:
            assert compiler == prefix / 'bin/c++'
        else:
            assert compiler.is_relative_to(state / 'envs')

        def clang_check():
            # Only the exact driver from the compilation database may supply implicit include dirs.
            return subprocess.run(['clangd', f'--compile-commands-dir={build}', f'--check={source}',
                                   f'--query-driver={compiler}'], cwd=work, text=True, capture_output=True)

        checked = clang_check()
        assert checked.returncode == 0, checked.stderr
        roots = state / 'roots/projects'
        root, = roots.iterdir()
        previous = root.read_bytes()
        assert prefix.name.encode() in previous.splitlines()
        second = serve('2.0')
        updated = grip('update', 'gcc')
        assert [s for s in updated.stderr.splitlines() if s.startswith('Project environment')] == [
            f'Project environment `{name}` changed; reconfigure its build directories (`cmake -B build --fresh` or a new build directory).'
            for name in ['default', 'ci']]
        assert 'reconfigure' not in grip('update', 'gcc').stderr
        lock = (work / 'gripsack.lock').read_text()
        assert second.sha256('gcc') in lock and first.sha256('gcc') not in lock
        assert root.read_bytes() == previous
        if reload:
            grip('--locked', 'run', '--', 'true')  # .envrc runs `direnv dump`; both exit and release the lease
            assert prefix_digest([second.sha256('gcc')]).encode() in root.read_bytes().splitlines()
        grip('gc')
        source.write_text(program.replace('CODE', 'fixture_code + 23'))  # force recompilation
        result = run(*build_args, cwd=work, host=host, env={'GRIPSACK_CONDA_HELPER': HELPER})
        checked = clang_check()
        if reload:
            assert not compiler.exists() and not prefix.exists()
            assert result.returncode != 0 and str(compiler) in result.stdout + result.stderr
            assert checked.returncode != 0 and "'fixture-sdk.hpp' file not found" in checked.stderr, checked.stderr
            assert build.is_dir()  # Gripsack never removes the user's build cache
        else:
            assert result.returncode == 0, result.stdout + result.stderr
            assert checked.returncode == 0, checked.stderr
            assert subprocess.run([build / 'demo']).returncode == 23
    finally:
        host.stop()
