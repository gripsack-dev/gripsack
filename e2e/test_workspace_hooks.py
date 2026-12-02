"""Workspace hooks use the same durable activation and replay protocol as modules."""
import json
import shlex

import pytest
from conftest import grip
from test_workspace_files import manifest


IMPORTS = '''import {
  defineWorkspace, workspace, profile, file, literalText, trackedCopyTo,
  hook, exec, lit,
} from "@gripsack/core";
'''


def declare(repo, hooks, *, content="active", selected=None):
    repo.mkdir(exist_ok=True)
    definitions = []
    names = []
    for name, trigger, argv in hooks:
        definitions.append(
            f'const {name} = hook({json.dumps(name)}, {{trigger: {json.dumps(trigger)}, '
            'run: exec({argv: [' + ','.join(f'lit({json.dumps(arg)})' for arg in argv) + ']})});'
        )
        names.append(name)
    profiles = selected if selected is not None else names
    (repo / "gripsack.ts").write_text(
        IMPORTS + '\n'.join(definitions)
        + '\nexport default defineWorkspace(() => workspace({outputs: ['
        + ','.join(names)
        + (',' if names else '')
        + 'profile("personal", {files: [file({content: literalText('
        + json.dumps(content)
        + '), destination: trackedCopyTo("~/.workspace-hook-owned")})], hooks: ['
        + ','.join(json.dumps(name) for name in profiles) + ']})]}));\n'
    )


def run(repo, *args):
    result = grip(*args, cwd=repo)
    assert result.returncode == 0, result.stdout + result.stderr
    return result


def outcomes(repo):
    return json.loads(run(repo, "hooks", "list", "--json").stdout)["intents"]


def current(sandbox):
    return (sandbox / ".local/share/gripsack/current").readlink()


def append(path, label="", exit_code=0):
    script = (
        f"printf '%s:%s:%s\\n' {shlex.quote(label)} "
        '"$GRIPSACK_ACTIVATION_INTENT_ID" "$GRIPSACK_ACTIVATION_ATTEMPT" '
        f'>> {shlex.quote(str(path))}; exit {exit_code}'
    )
    return ["/bin/sh", "-c", script]


def test_public_literal_hook_executes_and_readonly_commands_do_not(sandbox):
    repo = sandbox / "hooks"
    effect = sandbox / "effects"
    declare(repo, [("after", "post_link", ["/usr/bin/true"]),
                   ("effect", "post_activate", append(effect))])
    run(repo, "check")
    run(repo, "plan")
    assert not effect.exists()
    assert not (sandbox / ".workspace-hook-owned").exists()
    run(repo, "apply")
    rows = outcomes(repo)
    assert len(rows) == 2
    assert all(row["state"] == {"kind": "succeeded", "attempt": 1} for row in rows)
    assert (sandbox / ".workspace-hook-owned").read_text() == "active"
    before = effect.read_bytes()
    generation = current(sandbox)
    run(repo, "apply")
    assert effect.read_bytes() == before
    assert current(sandbox) == generation
    assert outcomes(repo) == rows


def test_complete_noop_preserves_identity_but_repair_is_a_new_activation(sandbox):
    repo = sandbox / "hooks"
    effect = sandbox / "effects"
    destination = sandbox / ".workspace-hook-owned"
    declare(repo, [("after", "post_link", append(effect))])
    run(repo, "apply")
    original = manifest(sandbox)
    metadata = destination.stat()
    original_rows = outcomes(repo)
    for _ in range(2):
        run(repo, "apply")
        assert manifest(sandbox) == original
        assert (destination.stat().st_ino, destination.stat().st_mtime_ns) == (
            metadata.st_ino, metadata.st_mtime_ns)
        assert outcomes(repo) == original_rows
    # Identical retained identity does not erase an actual host repair event.
    destination.unlink()
    run(repo, "apply")
    repaired = manifest(sandbox)
    assert repaired["modules"] == original["modules"]
    assert repaired["number"] != original["number"]
    assert destination.read_text() == "active"
    assert len(effect.read_text().splitlines()) == 2
    assert len(outcomes(repo)) == 2
    run(repo, "apply")
    assert manifest(sandbox) == repaired
    assert len(effect.read_text().splitlines()) == 2


def test_hooks_run_after_flip_in_declared_order_and_inert_hooks_stay_inert(sandbox):
    repo = sandbox / "hooks"
    effect = sandbox / "order"
    owned = sandbox / ".workspace-hook-owned"
    # Lexical hook name order deliberately differs from profile declaration order.
    first = ["/bin/sh", "-c", f'test "$(cat {shlex.quote(str(owned))})" = active && '
             + append(effect, "first")[2]]
    declare(repo, [("zfirst", "post_link", first),
                   ("asecond", "post_activate", append(effect, "second")),
                   ("unused", "post_link", append(effect, "must-not-run"))],
            selected=["zfirst", "asecond"])
    run(repo, "apply")
    assert [line.split(':')[0] for line in effect.read_text().splitlines()] == ["first", "second"]
    assert all(row["state"]["kind"] == "succeeded" for row in outcomes(repo))


def test_failed_hook_is_degraded_without_rollback_or_automatic_retry(sandbox):
    repo = sandbox / "hooks"
    effect = sandbox / "failed"
    declare(repo, [("after", "post_link", append(effect, exit_code=9))])
    run(repo, "apply")
    rows = outcomes(repo)
    assert rows[0]["state"] == {"kind": "failed", "attempt": 1}
    assert rows[0]["processes"][0]["exit_code"] == 9
    assert (sandbox / ".workspace-hook-owned").read_text() == "active"
    generation = current(sandbox)
    before = effect.read_bytes()
    run(repo, "apply")
    assert current(sandbox) == generation
    assert effect.read_bytes() == before
    assert outcomes(repo) == rows
    refused = grip("rollback", cwd=repo)
    assert refused.returncode != 0
    assert "nothing to roll back to" in refused.stderr
    assert current(sandbox) == generation
    assert effect.read_bytes() == before
    assert outcomes(repo) == rows
    # A different generation can activate without retrying the failed hook.
    # Explicit rollback is deliberate reactivation, not automatic recovery.
    declare(repo, [], content="replacement")
    run(repo, "apply")
    assert current(sandbox).name != generation.name
    assert (sandbox / ".workspace-hook-owned").read_text() == "replacement"
    assert effect.read_bytes() == before
    run(repo, "rollback", generation.name)
    assert current(sandbox).name == generation.name
    assert (sandbox / ".workspace-hook-owned").read_text() == "active"
    assert len(effect.read_text().splitlines()) == 2
    restored = outcomes(repo)
    assert len(restored) == 2
    assert len({row["intent"] for row in restored}) == 2
    assert len({row["activation"] for row in restored}) == 2
    assert all(row["state"] == {"kind": "failed", "attempt": 1} for row in restored)


def test_hook_launches_only_while_its_selection_is_current(sandbox):
    """P4 (plan/0056 F2 step 5): each launch re-checks `current` against the
    batch's selection. A hook that moves `current` (an external writer the
    lifecycle lock cannot exclude) stops every later hook; the next run
    supersedes them, so they never run."""
    repo = sandbox / "hooks"
    effect = sandbox / "effects"
    declare(repo, [], content="one")
    run(repo, "apply")
    first = current(sandbox)
    link = sandbox / ".local/share/gripsack/current"
    repoint = ["/bin/sh", "-c", f"ln -sfn {shlex.quote(str(first))} {shlex.quote(str(link))}"]
    declare(repo, [("repoint", "post_link", repoint),
                   ("later", "post_link", append(effect, "later"))], content="two")
    result = run(repo, "apply")
    assert current(sandbox) == first
    assert not effect.exists(), "a hook ran after its selection stopped being current"
    assert "activation evidence retained" in result.stdout + result.stderr
    repointed, later = outcomes(repo)  # ledger order
    assert repointed["state"] == {"kind": "succeeded", "attempt": 1}
    assert later["state"] == {"kind": "started", "attempt": 1}
    declare(repo, [], content="three")
    run(repo, "apply")
    assert not effect.exists()
    assert {"kind": "superseded", "last_attempt": 1} in [row["state"] for row in outcomes(repo)]


@pytest.mark.parametrize("cut,before_count,attempt,after_count", [
    ("hook-after-start", 0, 2, 1),
    ("hook-after-effect", 1, 2, 2),
    ("hook-after-receipt", 1, 1, 1),
    ("hooks-before-cleanup", 1, 1, 1),
])
def test_workspace_hook_replay_keeps_identity_and_durable_outcomes(
        sandbox, monkeypatch, cut, before_count, attempt, after_count):
    repo = sandbox / "hooks"
    effect = sandbox / "effects"
    declare(repo, [("after", "post_link", append(effect))])
    monkeypatch.setenv("GRIPSACK_ACTIVATION_INTENT_ID", "forged")
    monkeypatch.setenv("GRIPSACK_ACTIVATION_ATTEMPT", "999")
    monkeypatch.setenv("GRIPSACK_CRASH_AFTER", cut)
    assert grip("apply", cwd=repo).returncode != 0
    before = effect.read_text().splitlines() if effect.exists() else []
    assert len(before) == before_count
    pending = outcomes(repo)
    identity = pending[0]["intent"]
    assert identity != "forged"
    generation = current(sandbox)
    monkeypatch.delenv("GRIPSACK_CRASH_AFTER")
    run(repo, "apply")
    assert current(sandbox) == generation
    lines = effect.read_text().splitlines()
    assert len(lines) == after_count
    assert lines[-1] == f":{identity}:{attempt}"
    final = outcomes(repo)
    assert len(final) == 1
    assert final[0]["intent"] == identity
    assert final[0]["state"] == {"kind": "succeeded", "attempt": attempt}
    assert not final[0]["pending"]


def test_removal_and_rollback_use_retained_hook_not_current_source(sandbox):
    repo = sandbox / "hooks"
    effect = sandbox / "removed"
    declare(repo, [("removed", "on_remove", append(effect, "old")),
                   ("after", "post_link", ["/usr/bin/true"])])
    run(repo, "apply")
    original = current(sandbox)
    assert not effect.exists()
    # Removing the whole owner fires on_remove; merely editing its hook list does not.
    (repo / "gripsack.ts").write_text(
        IMPORTS + 'export default defineWorkspace(() => workspace({outputs: [profile("empty", {})]}));\n'
    )
    run(repo, "apply")
    assert effect.read_text().splitlines()[0].startswith("old:")
    assert not (sandbox / ".workspace-hook-owned").exists()
    run(repo, "rollback", original.name)
    assert (sandbox / ".workspace-hook-owned").read_text() == "active"
    assert len(effect.read_text().splitlines()) == 1
    restored = [row for row in outcomes(repo) if row["contributors"] == [
        {"module": "personal", "trigger": "post_link"}]]
    assert len(restored) == 2
    assert len({row["intent"] for row in restored}) == 2


def test_workspace_actions_cannot_enter_legacy_plan_version(sandbox, monkeypatch):
    repo, effect = sandbox / "hooks", sandbox / "effects"
    declare(repo, [("after", "post_link", append(effect))])
    monkeypatch.setenv("GRIPSACK_CRASH_AFTER", "before-adapters")
    assert grip("apply", cwd=repo).returncode != 0
    home = sandbox / ".local/share/gripsack"
    pointer_path = home / "activation.json"
    pointer = json.loads(pointer_path.read_text())
    assert pointer["version"] == 2
    plan_path = home / "activation" / pointer["instance"] / "plan.json"
    plan = json.loads(plan_path.read_text())
    assert plan["version"] == 2
    plan["version"] = 1
    pointer["version"] = 1
    plan_path.write_text(json.dumps(plan))
    pointer_path.write_text(json.dumps(pointer))
    monkeypatch.delenv("GRIPSACK_CRASH_AFTER")
    refused = grip("apply", cwd=repo)
    assert refused.returncode != 0
    assert not effect.exists()
    assert pointer_path.exists()
    assert (sandbox / ".workspace-hook-owned").read_text() == "active"


def test_workspace_manifest_requires_versioned_envelope_before_rollback(sandbox):
    repo, effect = sandbox / "hooks", sandbox / "effects"
    declare(repo, [("after", "post_link", append(effect))])
    run(repo, "apply")
    original = effect.read_bytes()
    path = sandbox / ".local/share/gripsack/current/manifest.json"
    manifest = json.loads(path.read_text())
    assert manifest["version"] == 2 and "number" not in manifest
    path.write_text(json.dumps(manifest["generation"]))
    refused = grip("rollback", current(sandbox).name, cwd=repo)
    assert refused.returncode != 0
    assert effect.read_bytes() == original


def test_package_hook_rollback_reuses_frozen_package_and_context(sandbox):
    from conftest import make_toolchain_tarball
    effect = sandbox / "package-effects"
    script = b"#!/bin/sh\n" + append(effect, "package")[2].encode() + b"\n"
    archive = make_toolchain_tarball(sandbox / "hooks.tar.gz", {"bin/probe": script})
    repo = sandbox / "hooks"
    repo.mkdir()
    (repo / "gripsack.ts").write_text('''import {
      defineWorkspace, workspace, profile, hook, exec, packageCommand,
      pkg, provider, tarball,
    } from "@gripsack/core";
    export default defineWorkspace(ctx => workspace({outputs: [
      pkg("tools", {producer: provider(tarball(''' + json.dumps(archive.as_uri()) + ''')),
        commands: {probe: "bin/probe"}, target: {os: ctx.facts.os, arch: ctx.facts.arch},
        layout: {kind: "relocatable"}}),
      hook("after", {trigger: "post_link", run: exec({argv: [packageCommand("tools", "probe")]})}),
      profile("personal", {hooks: ["after"]}),
    ]}));\n''')
    run(repo, "update", "tools")
    run(repo, "apply")
    original = current(sandbox)
    assert len(effect.read_text().splitlines()) == 1
    (repo / "gripsack.ts").write_text(
        IMPORTS + 'export default defineWorkspace(() => workspace({outputs: [profile("empty", {})]}));\n'
    )
    archive.unlink()
    run(repo, "apply")
    run(repo, "rollback", original.name)
    assert len(effect.read_text().splitlines()) == 2
    assert all(line.startswith("package:") for line in effect.read_text().splitlines())
    assert all(row["state"]["kind"] == "succeeded" for row in outcomes(repo))


def test_replay_refuses_changed_retained_context_before_effect(sandbox, monkeypatch):
    from pathlib import Path
    repo, effect = sandbox / "hooks", sandbox / "effects"
    declare(repo, [("after", "post_link", append(effect))])
    monkeypatch.setenv("GRIPSACK_CRASH_AFTER", "hook-after-start")
    assert grip("apply", cwd=repo).returncode != 0
    home = sandbox / ".local/share/gripsack"
    manifest = json.loads((home / "current/manifest.json").read_text())["generation"]
    action = manifest["modules"]["personal"]["intents"][0]["action"]
    context = Path(action["context"])
    context.chmod(0o600)
    context.write_bytes(context.read_bytes() + b"\n")
    identity = outcomes(repo)[0]["intent"]
    monkeypatch.delenv("GRIPSACK_CRASH_AFTER")
    monkeypatch.setenv("GRIPSACK_FS_RECOVER_ONLY", "1")
    run(repo, "apply")
    assert not effect.exists()
    row = outcomes(repo)[0]
    assert row["intent"] == identity
    assert row["state"] == {"kind": "failed", "attempt": 2}
    assert not row["processes"]
    assert row["failure"]["kind"] == "admission"
    assert (sandbox / ".workspace-hook-owned").read_text() == "active"


def test_run_bash_package_interpreter_freezes_argv_and_replays_identity(sandbox, monkeypatch):
    import hashlib
    from conftest import make_toolchain_tarball
    effect = sandbox / "bash-effects"
    directory = sandbox / "bash-working-directory"
    directory.mkdir()
    # A real package-owned Bash launcher: the exact script and its platform
    # interpreter are byte-bound by native admission, and it forwards the
    # frozen strict options, -c body and $0 label to actual Bash.
    launcher = b'#!/bin/bash\nexec /bin/bash "$@"\n'
    archive = make_toolchain_tarball(sandbox / "bash.tar.gz", {"bin/bash": launcher})
    digest = hashlib.sha256(launcher).hexdigest()
    body = r'''
        [[ -n $BASH_VERSION ]] || exit 20
        [[ $0 == gripsack-bash ]] || exit 21
        [[ $- == *e* && $- == *u* ]] || exit 22
        [[ :$SHELLOPTS: == *:pipefail:* ]] || exit 23
        [[ \${MARKER:-missing} == "two words" && $PWD == "$EXPECTED_CWD" ]] || exit 24
        printf "%s:%s:%s:%s\n" "$MARKER" "$0" \
          "$GRIPSACK_ACTIVATION_INTENT_ID" "$GRIPSACK_ACTIVATION_ATTEMPT" >> "$EFFECT"
    '''
    repo = sandbox / "bash-hooks"
    repo.mkdir()
    (repo / "gripsack.ts").write_text('''import {
      defineWorkspace, workspace, profile, hook, bash, packageCommand, lit,
      pkg, provider, tarball,
    } from "@gripsack/core";
    export default defineWorkspace(ctx => workspace({outputs: [
      pkg("shell", {producer: provider(tarball(''' + json.dumps(archive.as_uri()) + ''')),
        commands: {bash: "bin/bash"}, target: {os: ctx.facts.os, arch: ctx.facts.arch},
        layout: {kind: "relocatable"}}),
      hook("after", {trigger: "post_link", run: bash`''' + body + '''`
        .interpreter(packageCommand("shell", "bash", ''' + json.dumps(digest) + '''))
        .cwd(lit(''' + json.dumps(str(directory)) + '''))
        .env("MARKER", lit("two words"))
        .env("EFFECT", lit(''' + json.dumps(str(effect)) + '''))
        .env("EXPECTED_CWD", lit(''' + json.dumps(str(directory)) + '''))
        .build()}),
      profile("personal", {hooks: ["after"]}),
    ]}));\n''')
    run(repo, "update", "shell")
    run(repo, "check")
    assert not effect.exists()
    monkeypatch.setenv("GRIPSACK_CRASH_AFTER", "hook-after-effect")
    assert grip("apply", cwd=repo).returncode != 0
    pending = outcomes(repo)
    assert len(pending) == 1
    assert pending[0]["state"] == {"kind": "started", "attempt": 1}
    identity = pending[0]["intent"]
    assert effect.read_text().splitlines() == [f"two words:gripsack-bash:{identity}:1"]
    generation = current(sandbox)
    monkeypatch.delenv("GRIPSACK_CRASH_AFTER")
    run(repo, "apply")
    expected = [f"two words:gripsack-bash:{identity}:{attempt}" for attempt in (1, 2)]
    assert effect.read_text().splitlines() == expected
    final = outcomes(repo)
    assert len(final) == 1
    assert final[0]["intent"] == identity
    assert final[0]["state"] == {"kind": "succeeded", "attempt": 2}
    assert not final[0]["pending"]
    assert current(sandbox) == generation
    run(repo, "apply")
    assert effect.read_text().splitlines() == expected
    assert outcomes(repo) == final


def test_sh_tag_runs_a_multiline_body_on_the_host_posix_shell(sandbox):
    """sh`...` (#444): dedented literal body, typed env, /bin/sh -e -u, no pipefail."""
    repo = sandbox / "sh-hooks"
    repo.mkdir()
    effect = sandbox / "sh-effect"
    (repo / "gripsack.ts").write_text(r'''import {
  defineWorkspace, workspace, profile, file, literalText, trackedCopyTo,
  hook, lit, sh,
} from "@gripsack/core";
const register = hook("register", {
  trigger: "post_link",
  run: sh`
    # A POSIX body: dash would reject -o pipefail, so sh never passes it.
    printf '%s|%s\n' "$MESSAGE" "$0" >> "$EFFECT"
    case "$(cat "$HOME/.workspace-hook-owned")" in
      active) printf 'linked\n' >> "$EFFECT" ;;
    esac
  `.env("MESSAGE", lit("two words; not shell code")).env("EFFECT", lit(''' + json.dumps(str(effect)) + r''')).build(),
});
const strict = hook("strict", {
  trigger: "post_link",
  run: sh`
    printf '%s\n' "$NOT_DECLARED"
  `.build(),
});
export default defineWorkspace(() => workspace({outputs: [register, strict,
  profile("personal", {files: [file({content: literalText("active"),
    destination: trackedCopyTo("~/.workspace-hook-owned")})], hooks: ["register", "strict"]})]}));
''')
    planned = run(repo, "plan")
    assert "/bin/sh" in planned.stdout + planned.stderr
    run(repo, "apply")
    assert effect.read_text() == "two words; not shell code|gripsack-sh\nlinked\n"
    rows = outcomes(repo)
    # -u is on: an undeclared variable fails the hook (degraded, never rolled back).
    assert sorted(row["state"]["kind"] for row in rows) == ["failed", "succeeded"], rows
    assert (sandbox / ".workspace-hook-owned").read_text() == "active"


def bash_workspace(sandbox, repo, *, hook_body=None, check_body=None, content="active"):
    """A workspace whose bash bodies run through a package-owned two-line
    `bash` wrapper, optionally as a post_link hook and/or a file check."""
    import hashlib
    from conftest import make_toolchain_tarball
    launcher = b'#!/bin/bash\nexec /bin/bash "$@"\n'
    archive = make_toolchain_tarball(sandbox / "bash-syntax.tar.gz", {"bin/bash": launcher})
    digest = hashlib.sha256(launcher).hexdigest()
    interpreter = '.interpreter(packageCommand("shell", "bash", ' + json.dumps(digest) + '))'
    outputs = ['''pkg("shell", {producer: provider(tarball(''' + json.dumps(archive.as_uri()) + ''')),
        commands: {bash: "bin/bash"}, target: {os: ctx.facts.os, arch: ctx.facts.arch},
        layout: {kind: "relocatable"}})''']
    hooks, checks = "", ""
    if hook_body is not None:
        outputs.append('hook("after", {trigger: "post_link", run: bash`' + hook_body + '`' + interpreter + '.build()})')
        hooks = '"after"'
    if check_body is not None:
        outputs.append('check("validate", {subject: "personal", run: bash`' + check_body + '`' + interpreter + '.build()})')
        checks = ', checks: [{check: "validate", subject: "rendered", stage: "pre_flip"}]'
    outputs.append('profile("personal", {files: [file({content: literalText(' + json.dumps(content)
                   + '), destination: trackedCopyTo("~/.workspace-hook-owned")' + checks + '})], hooks: [' + hooks + ']})')
    repo.mkdir(exist_ok=True)
    (repo / "gripsack.ts").write_text('''import {
      defineWorkspace, workspace, profile, hook, check, bash, packageCommand,
      file, literalText, trackedCopyTo, pkg, provider, tarball,
    } from "@gripsack/core";
    export default defineWorkspace(ctx => workspace({outputs: [
      ''' + ',\n      '.join(outputs) + '''
    ]}));\n''')


def source_line(repo, needle):
    lines = (repo / "gripsack.ts").read_text().splitlines()
    return next(index for index, text in enumerate(lines, 1) if needle in text)


@pytest.mark.parametrize("kind", ["hook", "check"])
def test_bash_syntax_error_refuses_apply_and_cites_the_authored_line(sandbox, kind):
    repo, effect = sandbox / "bash-syntax", sandbox / "syntax-effects"
    destination = sandbox / ".workspace-hook-owned"
    good = f'\n        echo ok >> {shlex.quote(str(effect))}\n      '
    bad = f'\n        echo first >> {shlex.quote(str(effect))}\n        if then\n        fi\n      '
    key = "hook_body" if kind == "hook" else "check_body"
    bash_workspace(sandbox, repo, **{key: good}, content="old")
    run(repo, "update", "shell")
    run(repo, "apply")
    generation = current(sandbox)
    assert destination.read_text() == "old"
    effects = effect.read_bytes() if effect.exists() else b""
    bash_workspace(sandbox, repo, **{key: bad}, content="new")
    line = source_line(repo, "if then")
    result = grip("apply", cwd=repo)
    output = result.stdout + result.stderr
    assert result.returncode != 0, output
    assert "syntax error" in output and "then" in output, output
    assert f"gripsack.ts:{line}" in output, output
    assert "gripsack-bash: -c: line" not in output, output
    assert current(sandbox) == generation
    assert destination.read_text() == "old"
    assert (effect.read_bytes() if effect.exists() else b"") == effects
    # Plan and check never launch the interpreter, so they do not refuse.
    run(repo, "check")
    run(repo, "plan")


@pytest.mark.parametrize("kind", ["hook", "check"])
def test_bash_extglob_body_passes_the_syntax_check(sandbox, kind):
    repo, effect = sandbox / "bash-extglob", sandbox / "extglob-effects"
    body = f'''
        shopt -s extglob
        for name in !(skipped); do :; done
        echo extglob >> {shlex.quote(str(effect))}
      '''
    bash_workspace(sandbox, repo, **{"hook_body" if kind == "hook" else "check_body": body})
    run(repo, "update", "shell")
    run(repo, "apply")
    assert (sandbox / ".workspace-hook-owned").read_text() == "active"
    assert effect.read_text().strip() == "extglob"
