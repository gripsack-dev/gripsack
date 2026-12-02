/** Workspace contract: named outputs, immutable command authoring,
 *  reference admission, literal Bash and pure deterministic emission. */

import assert from "node:assert/strict";
import { emitWorkspaceIr } from "../src/advanced.ts";
import {
  artifact,
  artifactFile,
  bash,
  check,
  conda,
  daily,
  environment,
  exec,
  file,
  hook,
  hostPath,
  identity,
  lit,
  literalText,
  managedBlock,
  packageCommand,
  pkg,
  pixi,
  profile,
  provider,
  repoFile,
  runBash,
  schedule,
  sh,
  symlinkTo,
  targetPlatform,
  task,
  templateText,
  trackedCopyTo,
  weekly,
  workspace,
} from "../src/workspace.ts";
import type { CondaSystemRequirements, HostRuntimeSpec, WorkspaceArg, WorkspaceValue } from "../src/workspace.ts";
import { githubRelease, tarball } from "../src/fetch.ts";
import type { HostFacts } from "../src/index.ts";
import { thrownDiagnostic } from "./diagnostic.ts";
import { fileURLToPath } from "node:url";

const facts: HostFacts = { os: "linux", arch: "x86_64", libc: "glibc-2.36", hostname: "box" };
const linux = { os: "linux", arch: "x86_64" } as const;
const relocatable = { kind: "relocatable" } as const;
const fixedTools = { kind: "fixed_prefix", prefix: "/opt/tools" } as const;

const emit = (value: WorkspaceValue, tags: string[] = []) =>
  JSON.parse(emitWorkspaceIr(value, facts, tags));

/** The full kitchen sink: every output kind wired through typed refs. */
function kitchenSink(): WorkspaceValue {
  const bash = pkg("bash", {
    producer: provider(tarball("https://example.invalid/bash.tar.gz")),
    commands: { bash: "bin/bash" },
    target: linux,
    layout: relocatable,
  });
  const toolsBin = pkg("tools-bin", {
    producer: provider(githubRelease({ repo: "example/tools", asset: "tools-{version}.tar.gz" })),
    commands: { tools: "bin/tools" },
    runtime: ["bash"],
    target: linux,
    layout: fixedTools,
  });
  const toolsOk = check("tools-ok", {
    run: exec({ argv: [packageCommand("tools-bin", "tools"), lit("--version")] }),
    subject: "tools-bin",
  });
  // This environment selects relocatable Bash.
  const dev = environment("dev", {
    packages: ["bash"],
    target: linux,
    env: { TOOLS_HOME: artifact("tools-bin", ".") },
  });
  const build = task("build", { steps: [exec({
    argv: [packageCommand("tools-bin", "tools"), lit("build")],
    cwd: { kind: "literal", value: "." },
  })], deps: ["lint"],
  environment: "dev",
  checks: ["tools-ok"], });
  const lint = task("lint", { steps: [exec({ argv: [packageCommand("tools-bin", "tools"), lit("lint")] })], environment: "dev", });
  const nightly = schedule("nightly", { task: "build", trigger: weekly("fri", "03:30") });
  const reload = hook("reload", {
    run: exec({ argv: [lit("true")] }),
    trigger: "post_activate",
  });
  const me = profile("me", {
    files: [
      file({ content: literalText("x=1\n"), destination: symlinkTo("~/.xrc") }),
      file({
        source: repoFile("dotfiles/bashrc.sh"),
        content: identity(),
        destination: managedBlock("~/.bashrc", "#"),
      }),
      file({
        source: artifactFile("tools-bin", "share/tools.toml"),
        content: templateText("editor = {{ editor }}", { editor: "hx" }),
        destination: trackedCopyTo("~/.config/tools.toml"),
      }),
    ],
    environment: "dev",
    schedules: ["nightly"],
    hooks: ["reload"],
  });
  return workspace({
    outputs: [
      bash,
      toolsBin,
      toolsOk,
      dev,
      build,
      lint,
      nightly,
      reload,
      me,
    ],
  });
}


Deno.test("duplicate output names throw at declaration with both sites", () => {
  const a = profile("same", {});
  const b = profile("same", {});
  const diagnostic = thrownDiagnostic(
    () => workspace({ outputs: [a, b] }),
    "E125",
  );
  assert.equal(diagnostic.labels.length, 2);
  assert.notEqual(diagnostic.labels[0]?.note, diagnostic.labels[1]?.note);
  const [first, again] = diagnostic.labels.map((label) => label.span);
  assert.ok(first?.file.endsWith("workspace.test.ts"));
  assert.ok(first && again, "both labels carry spans");
  assert.ok(again?.file.endsWith("workspace.test.ts"));
  assert.ok(first.line !== again.line, "both declaration lines labeled");
});

Deno.test("duplicate output names throw at emit for hand-built values", () => {
  const a = profile("same", {});
  const node = JSON.parse(JSON.stringify(a.ir));
  const fake = {
    __gripsack: "workspace",
    ir: { span: { file: "fake.ts", line: 1 }, outputs: [node, node] },
  } as unknown as WorkspaceValue;
  const diagnostic = thrownDiagnostic(
    () => emitWorkspaceIr(fake, facts),
    "E125",
  );
  assert.equal(diagnostic.labels.length, 2, "both declaration spans labeled");
});

Deno.test("Bash rejects JavaScript interpolation at its source line", async () => {
  const file = (await Deno.readTextFile(new URL(import.meta.url))).split("\n");
  const evaluated = thrownDiagnostic(
    // @ts-expect-error JavaScript substitutions are not typed command bindings.
    () => bash`echo ${"dynamic"}`,
    "E130",
  );
  const site = file.findIndex((line) => line.includes('() => bash`echo ${"dynamic"}`')) + 1;
  assert.ok(site > 0);
  assert.equal(evaluated.labels[0]?.span?.file, fileURLToPath(import.meta.url));
  assert.equal(evaluated.labels[0]?.span?.line, site);
  const multiline = thrownDiagnostic(
    () => bash`
      echo before
      ${"dynamic" as never}
    `,
    "E130",
  );
  const multilineSite = file.findIndex((line) => line.trim() === '${"dynamic" as never}') + 1;
  assert.equal(multiline.labels[0]?.span?.line, multilineSite);
});

Deno.test("Bash preserves shell syntax and decodes only template delimiters", () => {
  const body = bash`printf '%s\n' "\${VALUE:-fallback}" "$(printf ok)" \`printf backtick\``;
  const interpreter = packageCommand("bash", "bash");
  const command = body.interpreter(interpreter).build();
  assert.equal(command.body, 'printf \'%s\\n\' "${VALUE:-fallback}" "$(printf ok)" `printf backtick`');
  assert.deepEqual(command.options, ["-e", "-u", "-o", "pipefail"]);
  assert.equal(
    runBash({ interpreter, body: 'printf \'%s\\n\' "${VALUE:-fallback}" "$(printf ok)" `printf backtick`' }).body,
    command.body,
  );
  assert.equal(bash`printf '\\n'`.text, "printf '\\\\n'");
  assert.equal(bash`printf '%s' "\\\${VALUE}"`.text, 'printf \'%s\' "\\${VALUE}"');
  assert.equal(bash`printf '%s' "\\\`"`.text, 'printf \'%s\' "\\`"');
  const heredoc = bash`
    cat <<'EOF'
    \${literal} \n
    EOF
  `.interpreter(interpreter).build();
  assert.equal(heredoc.body, "cat <<'EOF'\n${literal} \\n\nEOF");
});

Deno.test("run_bash requires a declared package interpreter", () => {
  if (false) {
    // @ts-expect-error Ambient shell names are not valid authoring interpreters.
    runBash({ interpreter: lit("bash"), body: "true" });
  }
  for (const interpreter of [lit("bash"), artifact("tools", "bin/bash")]) {
    const diagnostic = thrownDiagnostic(
      () => runBash({ interpreter: interpreter as never, body: "true" }),
      "E128",
    );
    assert.ok(diagnostic.labels[0]?.span?.file.endsWith("workspace.test.ts"));
  }
});

Deno.test("run_bash maps dedented lines to the original template, not the call", async () => {
  const body = bash`
      echo one
      echo two
    `;
  const cmd = runBash({ interpreter: packageCommand("bash", "bash"), body });
  assert.equal(cmd.body, "echo one\necho two");
  const file = (await Deno.readTextFile(new URL(import.meta.url))).split("\n");
  const originalLine = (text: string) => file.findIndex((line) => line.trim() === text) + 1;
  assert.deepEqual(cmd.line_map, [originalLine("echo one"), originalLine("echo two")]);
  assert.ok(cmd.line_map![0]! < cmd.span.line, "body location precedes command construction");
  assert.match(cmd.span.file, /workspace\.test\.ts$/);
  const withoutDedent = bash`echo top
echo bottom`;
  const raw = runBash({ interpreter: packageCommand("bash", "bash"), body: withoutDedent });
  const openingLine = file.findIndex((line) => line.trim().startsWith("const withoutDedent = bash`echo top")) + 1;
  assert.ok(openingLine > 0 && file[openingLine]!.trim().startsWith("echo bottom"));
  assert.deepEqual(raw.line_map, [openingLine, openingLine + 1]);
  assert.throws(
    () => runBash({ interpreter: packageCommand("bash", "bash"), body: "\n  echo one" }),
    /multiline body needs bash/,
  );
  assert.throws(
    () => runBash({ interpreter: packageCommand("bash", "bash"), body: "echo one\necho two" }),
    /multiline body needs bash/,
  );
});

Deno.test("sh lowers to /bin/sh -e -u -c without pipefail and keeps literal rules", async () => {
  const command = sh`
      printf '%s\n' "\${MESSAGE:-ready}"
      jq . "$HOME/settings.json" >/dev/null
    `.env("MESSAGE", lit("two words")).cwd(hostPath("/tmp")).build();
  assert.equal(command.kind, "exec");
  assert.deepEqual(command.argv, [
    { kind: "literal", value: "/bin/sh" },
    { kind: "literal", value: "-e" },
    { kind: "literal", value: "-u" },
    { kind: "literal", value: "-c" },
    { kind: "literal", value: 'printf \'%s\\n\' "${MESSAGE:-ready}"\njq . "$HOME/settings.json" >/dev/null' },
    { kind: "literal", value: "gripsack-sh" },
  ]);
  assert.ok(!JSON.stringify(command.argv).includes("pipefail"), "POSIX sh has no pipefail");
  assert.deepEqual(command.env, { MESSAGE: { kind: "literal", value: "two words" } });
  assert.deepEqual(command.cwd, { kind: "host", path: "/tmp" });
  const file = (await Deno.readTextFile(new URL(import.meta.url))).split("\n");
  const site = file.findIndex((line) => line.trim() === "const command = sh`") + 1;
  assert.equal(command.span.line, site, "the command span is the template's opening line");
  assert.match(command.span.file, /workspace\.test\.ts$/);
  assert.ok(Object.isFrozen(command) && Object.isFrozen(command.argv));
  const evaluated = thrownDiagnostic(
    // @ts-expect-error JavaScript substitutions are not typed command bindings.
    () => sh`echo ${"dynamic"}`,
    "E130",
  );
  assert.match(evaluated.message, /^sh: JavaScript interpolation is not a literal shell body/);
  const interpolationSite = file.findIndex((line) => line.includes('() => sh`echo ${"dynamic"}`')) + 1;
  assert.equal(evaluated.labels[0]?.span?.line, interpolationSite);
});

Deno.test("sh pins an interpreter only through a declared package command", () => {
  const body = sh`echo pinned`;
  const pinned = body.with(packageCommand("shell", "dash")).env("B", lit("2")).env("A", lit("1")).build();
  assert.deepEqual(pinned.argv[0], { kind: "package_command", package: "shell", command: "dash" });
  assert.deepEqual(pinned.argv.slice(1).map((arg) => (arg as { value: string }).value), [
    "-e", "-u", "-c", "echo pinned", "gripsack-sh",
  ]);
  assert.deepEqual(Object.keys(pinned.env ?? {}), ["A", "B"]);
  assert.deepEqual(body.build().argv[0], { kind: "literal", value: "/bin/sh" }, "branches never share state");
  for (const ambient of [lit("bash"), hostPath("/bin/bash")]) {
    assert.throws(() => body.with(ambient as never));
  }
  const diagnostic = thrownDiagnostic(() => body.with(lit("bash") as never), "E128");
  assert.ok(diagnostic.labels[0]?.span?.file.endsWith("workspace.test.ts"));
  assert.throws(() => body.env("COMMAND", packageCommand("tools", "jq")), /environment values are/);
});

Deno.test("sh commands are accepted wherever exec commands are", () => {
  const ir = emit(workspace({
    outputs: [
      hook("register-mcp", {
        trigger: "post_link",
        run: sh`
          claude mcp add example -- example-server
        `.build(),
      }),
    ],
  }));
  const output = ir.workspace.outputs.find((o: { name: string }) => o.name === "register-mcp");
  assert.equal(output.run.kind, "exec");
  assert.equal(output.run.argv[4].value, "claude mcp add example -- example-server");
});

Deno.test("Bash fluent and object forms normalize without sharing mutable state", () => {
  const source = bash`echo "ready"`;
  const base = source.interpreter(packageCommand("bash", "bash"));
  const fluent = base
    .env("Z", lit("two words"))
    .env("A", artifact("payload", "src"))
    .cwd(hostPath("/tmp/build"))
    .build();
  const object = runBash({
    interpreter: packageCommand("bash", "bash"),
    body: source,
    env: { Z: lit("two words"), A: artifact("payload", "src") },
    cwd: hostPath("/tmp/build"),
    span: fluent.span,
  });
  assert.equal(JSON.stringify(fluent), JSON.stringify(object));
  assert.equal(base.build().env, undefined);
  assert.deepEqual(Object.keys(fluent.env ?? {}), ["A", "Z"]);
  const ambient = thrownDiagnostic(() => bash`true`.interpreter(lit("bash") as never), "E128");
  assert.ok(ambient.labels[0]?.span?.file.endsWith("workspace.test.ts"));
  assert.throws(() => base.env("COMMAND", packageCommand("tools", "jq")), /environment values are/);
  assert.throws(() => runBash({
    interpreter: packageCommand("bash", "bash"), body: "true", options: [],
  } as never), /unknown field "options"/);
  assert.ok(Object.isFrozen(source) && Object.isFrozen(source.span));
  assert.ok(Object.isFrozen(fluent) && Object.isFrozen(fluent.env));
  const elsewhere = runBash({
    interpreter: packageCommand("bash", "bash"),
    body: source,
    env: { A: artifact("payload", "src"), Z: lit("two words") },
    cwd: hostPath("/tmp/build"),
    span: { file: "elsewhere.ts", line: 100 },
  });
  const { span: _fluentSpan, ...fluentIdentity } = fluent;
  const { span: _elsewhereSpan, ...elsewhereIdentity } = elsewhere;
  assert.deepEqual(fluentIdentity, elsewhereIdentity);
});

Deno.test("fluent exec and object form emit the same command, preserving branches", () => {
  const base = exec(packageCommand("tools", "jq"));
  const withArg = base.arg(artifact("input", "data/file name.txt"));
  const fluent = withArg
    .env("Z_OUTPUT", lit("two words"))
    .env("A_INPUT", artifact("input", "."))
    .cwd(hostPath("/tmp/build"))
    .build();
  const object = exec({
    argv: [packageCommand("tools", "jq"), artifact("input", "data/file name.txt")],
    env: { Z_OUTPUT: lit("two words"), A_INPUT: artifact("input", ".") },
    cwd: hostPath("/tmp/build"),
    span: fluent.span,
  });
  assert.equal(JSON.stringify(fluent), JSON.stringify(object));
  assert.deepEqual(Object.keys(fluent.env ?? {}), ["A_INPUT", "Z_OUTPUT"]);
  assert.deepEqual(base.build().argv, [packageCommand("tools", "jq")]);
  assert.equal(withArg.build().env, undefined);
  assert.ok(Object.isFrozen(fluent));
  assert.throws(() => (fluent.argv as WorkspaceArg[]).push(lit("changed")), TypeError);
  assert.throws(() => base.env("COMMAND", packageCommand("tools", "jq")), /environment values are/);
});

Deno.test("environment names survive cloning even when shadowing a prototype key", () => {
  const env = Object.fromEntries([["__proto__", lit("literal value")]]);
  const fromFluent = exec(lit("env")).env("__proto__", lit("literal value")).build();
  const fromObject = exec({ argv: [lit("env")], env, span: fromFluent.span });
  assert.equal(JSON.stringify(fromObject), JSON.stringify(fromFluent));
  assert.deepEqual(JSON.parse(JSON.stringify(fromObject)).env["__proto__"], lit("literal value"));
});

Deno.test("file origin is optional only for literal content", () => {
  assert.throws(
    () => file({ content: identity(), destination: symlinkTo("~/.x") }),
    /source is required unless content is literalText/,
  );
  assert.throws(
    () =>
      file({
        content: templateText("{{ v }}", { v: "1" }),
        destination: symlinkTo("~/.x"),
      }),
    /source is required unless content is literalText/,
  );
  const literal = file({ content: literalText("x"), destination: symlinkTo("~/.x") });
  assert.equal(literal.source, undefined);
  const templated = file({
    source: repoFile("t/x.tmpl"),
    content: templateText("{{ v }}", { v: "1" }),
    destination: trackedCopyTo("~/.x"),
  });
  assert.equal(templated.source?.kind, "repo_file");
});

Deno.test("repository file origins reject path escapes before file admission", () => {
  for (const path of [
    "../outside", "/etc/passwd", "cfg/./settings", "cfg//settings",
    "cfg/", ".", "cfg\\..\\private", "cfg/\0private",
  ]) {
    assert.throws(() => repoFile(path), /normalized relative POSIX file path/);
    assert.throws(
      () => file({
        source: { kind: "repo_file", path },
        content: identity(),
        destination: trackedCopyTo("~/.config/tool"),
      }),
      /normalized relative POSIX file path/,
    );
  }
});

Deno.test("file destinations reject escapes at authoring, not just in decoded IR", () => {
  for (const destination of [
    trackedCopyTo("../escape"),
    symlinkTo("~"),
    managedBlock("~/a/../b", "gripsack"),
    trackedCopyTo("/trailing/"),
  ]) {
    assert.throws(
      () => file({ content: literalText("x"), destination }),
      /must be absolute or start with ~\//,
    );
  }
  // The same shape admits across every destination policy.
  file({ content: literalText("x"), destination: symlinkTo("~/.vimrc") });
  file({ content: literalText("x"), destination: trackedCopyTo("/etc/gripsack/tool.conf") });
  file({
    content: literalText("x"),
    destination: managedBlock("~/.shellrc", "gripsack:block"),
  });
});

Deno.test("emit rejects unknown output references with the reference span", () => {
  const t = task("build", { steps: [exec({ argv: [lit("true")] })], deps: ["ghost"], });
  const unknown = thrownDiagnostic(
    () => emitWorkspaceIr(workspace({ outputs: [t] }), facts),
    "E126",
  );
  assert.ok(unknown.labels[0]?.span?.file.endsWith("workspace.test.ts"));
});

Deno.test("emit rejects wrong-kind references naming both sites", () => {
  const dev = environment("dev", { packages: [], target: linux });
  const p = pkg("p", {
    producer: provider(tarball("https://example.invalid/p.tar.gz")),
    runtime: ["dev"],
    commands: { p: "bin/p" },
    target: linux,
    layout: relocatable,
  });
  const diagnostic = thrownDiagnostic(
    () => emitWorkspaceIr(workspace({ outputs: [dev, p] }), facts),
    "E126",
  );
  assert.equal(diagnostic.labels.length, 2, "reference and declaration spans labeled");
  assert.ok(diagnostic.labels[0]?.span?.line !== diagnostic.labels[1]?.span?.line);
});


Deno.test("emit rejects package_command refs to unknown commands", () => {
  const p = pkg("p", {
    producer: provider(tarball("https://example.invalid/x.tar.gz")),
    commands: { tool: "bin/tool" },
    target: linux,
    layout: relocatable,
  });
  const c = check("c", {
    run: exec({ argv: [packageCommand("p", "nope")] }),
    subject: "p",
  });
  const noCommand = thrownDiagnostic(
    () => emitWorkspaceIr(workspace({ outputs: [p, c] }), facts),
    "E126",
  );
  assert.match(noCommand.help ?? "", /provides: tool/);
  assert.ok(noCommand.labels[0]?.span?.file.endsWith("workspace.test.ts"));
});

Deno.test("emit rejects task dependency cycles", () => {
  const a = task("a", { steps: [exec({ argv: [lit("true")] })], deps: ["b"] });
  const b = task("b", { steps: [exec({ argv: [lit("true")] })], deps: ["a"] });
  const cycle = thrownDiagnostic(
    () => emitWorkspaceIr(workspace({ outputs: [a, b] }), facts),
    "E127",
  );
  assert.deepEqual(
    cycle.labels.map((label) => label.span?.line),
    [a.ir.span.line, b.ir.span.line],
  );
  assert.ok(cycle.labels.every((label) => label.span?.file.endsWith("workspace.test.ts")));
});

Deno.test("a provider-backed package needs no synthetic recipe", () => {
  const jq = pkg("jq", {
    producer: provider(githubRelease({ repo: "jqlang/jq", asset: "jq-{version}.tar.gz" })),
    commands: { jq: "bin/jq" },
    target: linux,
    layout: relocatable,
  });
  const ir = emit(workspace({ outputs: [jq] }));
  const producer = ir.workspace.outputs[0].producer;
  assert.equal(producer.kind, "provider");
  assert.equal(producer.provider.kind, "fetch");
  assert.equal(producer.provider.fetch.kind, "github_release");
  assert.equal(producer.provider.fetch.repo, "jqlang/jq");
  assert.ok(producer.provider.span.line >= 1, "provider fetch provenance");
  assert.match(producer.provider.span.file, /workspace\.test\.ts$/);
});

Deno.test("conda.environment emits the conda_environment wire and rejects bad specs", () => {
  const env = conda.environment({
    channels: ["conda-forge"],
    packages: { python: "3.12.*", numpy: "*" },
  });
  assert.equal(env.kind, "conda_environment");
  assert.deepEqual(env.channels, ["conda-forge"]);
  assert.deepEqual(env.packages, { python: "3.12.*", numpy: "*" });
  assert.equal(env.platforms, undefined, "platforms omitted unless declared");
  assert.match(env.span.file, /workspace\.test\.ts$/);

  const src = pkg("env-src", {
    producer: provider(conda.environment({
      channels: ["conda-forge"],
      packages: { python: "3.12.*" },
      platforms: [{ os: "linux", arch: "x86_64" }],
    })),
    commands: {},
    layout: { kind: "prefix_materialized" },
    target: linux,
  });
  const source = emit(workspace({ outputs: [src] })).workspace.outputs[0].producer.provider;
  assert.equal(source.kind, "conda_environment");
  assert.deepEqual(source.platforms, [{ os: "linux", arch: "x86_64" }]);

  assert.throws(
    () => conda.environment({ channels: [], packages: { python: "*" } }),
    /channels must be a non-empty array/,
  );
  assert.throws(
    () => conda.environment({ channels: ["conda-forge"], packages: {} }),
    /packages must declare at least one package/,
  );
  assert.throws(
    () => conda.environment({ channels: ["conda-forge"], packages: { Python: "3.12.*" } }),
    /"Python" must be a lowercase Conda package name/,
  );
  assert.throws(
    () => conda.environment({ channels: ["conda-forge"], packages: { python: "" } }),
    /non-empty MatchSpec/,
  );
});

Deno.test("v7 Conda solve baselines lower strictly and inherit source provenance", () => {
  const systemRequirements: CondaSystemRequirements = {
    libc: { family: "glibc", version: "2.28" }, linux: "4.18",
  };
  const source = conda.environment({
    channels: ["conda-forge"], packages: { python: "*" }, systemRequirements,
  });
  const output = pkg("python", {
    producer: provider(source), commands: { python: "bin/python" },
    target: linux, layout: { kind: "prefix_materialized" },
  });
  const envelope = emit(workspace({ outputs: [output] }));
  assert.equal(envelope.ir_version, 10);
  const wire = envelope.workspace.outputs[0].producer.provider;
  assert.deepEqual(wire.system_requirements, systemRequirements);
  assert.equal("systemRequirements" in wire, false);
  assert.deepEqual(wire.span, source.span);
  assert.equal("span" in wire.system_requirements, false);
  systemRequirements.libc!.version = "2.39";
  assert.equal(source.system_requirements!.libc!.version, "2.28");
  assert.ok(Object.isFrozen(source.system_requirements!.libc));
  assert.equal("system_requirements" in conda.environment({
    channels: ["conda-forge"], packages: { python: "*" },
  }), false);
  assert.deepEqual(conda.environment({
    channels: ["conda-forge"], packages: { python: "*" }, systemRequirements: {},
  }).system_requirements, {});
  for (const invalid of [
    null, [], { cuda: "12" }, { libc: null }, { libc: [] },
    { libc: { family: "musl", version: "1.2" } },
    { libc: { family: "glibc" } },
    { libc: { family: "glibc", version: "2.28", extra: true } },
    { libc: { family: "glibc", version: ">=2.28" } },
    { linux: "" }, { linux: 5.14 }, { linux: "5..14" }, { linux: "5.14\n" },
  ]) {
    assert.throws(() => conda.environment({
      channels: ["conda-forge"], packages: { python: "*" },
      systemRequirements: invalid as CondaSystemRequirements,
    }));
    assert.throws(() => provider({
      kind: "conda_environment", channels: ["conda-forge"], packages: { python: "*" },
      system_requirements: invalid as CondaSystemRequirements,
      span: { file: "wire.ts", line: 1 },
    }));
  }
});

Deno.test("Conda strict lowers to the wire only when it closes the platform libraries", () => {
  const open = conda.environment({ channels: ["conda-forge"], packages: { python: "*" } });
  assert.equal("strict" in open, false);
  assert.equal("strict" in conda.environment({
    channels: ["conda-forge"], packages: { python: "*" }, strict: false,
  }), false);
  const closed = conda.environment({
    channels: ["conda-forge"], packages: { python: "*" }, strict: true,
  });
  assert.equal(closed.strict, true);
  const output = pkg("python", {
    producer: provider(closed), commands: { python: "bin/python" },
    target: linux, layout: { kind: "prefix_materialized" },
  });
  assert.equal(emit(workspace({ outputs: [output] })).workspace.outputs[0].producer.provider.strict, true);
  assert.throws(() => conda.environment({
    channels: ["conda-forge"], packages: { python: "*" }, strict: "yes" as unknown as boolean,
  }), /strict must be a boolean/);
  assert.throws(() => provider({
    kind: "conda_environment", channels: ["conda-forge"], packages: { python: "*" },
    strict: 1 as unknown as boolean, span: { file: "wire.ts", line: 1 },
  }), /strict must be a boolean/);
});

Deno.test("v7 host runtime authority is ordered package policy, never producer data", () => {
  const producer = provider(tarball("https://example.invalid/tool.tar.gz"));
  const spec = {
    producer, commands: { tool: "bin/tool" },
    target: { ...linux, abi: "gnu" } as const, layout: relocatable,
    span: { file: "package.ts", line: 12 },
  };
  const libraryDirectories = ["/opt/bb/lib64", "/usr/local/lib"];
  const output = pkg("tool", { ...spec, hostRuntime: { libraryDirectories } });
  const wire = emit(workspace({ outputs: [output] })).workspace.outputs[0];
  assert.deepEqual(wire.host_runtime, { library_directories: libraryDirectories });
  assert.deepEqual(wire.span, spec.span);
  assert.equal("hostRuntime" in wire, false);
  assert.deepEqual(output.ir.producer, pkg("closed", spec).ir.producer);
  assert.equal("host_runtime" in pkg("closed", spec).ir, false);
  libraryDirectories.reverse();
  assert.deepEqual(output.ir.host_runtime!.library_directories, ["/opt/bb/lib64", "/usr/local/lib"]);
  assert.ok(Object.isFrozen(output.ir.host_runtime!.library_directories));
  for (const invalid of [
    null, [], {}, { libraryDirectories: [] }, { libraryDirectories: "/opt/lib" },
    { libraryDirectories: ["/opt/lib"], extra: true },
    ...["/", "relative", "/opt//lib", "/opt/lib/", "/opt/./lib", "/opt/../lib",
      "/opt\\lib", "/opt:lib", "/opt;lib", "/opt/$LIB", "/opt/\0lib", "/opt/\nlib", "/opt/\x7flib"]
      .map((path) => ({ libraryDirectories: [path] })),
    { libraryDirectories: ["/opt/lib", "/opt/lib"] },
    { libraryDirectories: [7] },
  ]) {
    assert.throws(() => pkg("invalid", { ...spec, hostRuntime: invalid as HostRuntimeSpec }));
  }
  for (const target of [linux, { ...linux, abi: "musl" } as const]) {
    assert.throws(() => pkg("invalid", {
      ...spec, target, hostRuntime: { libraryDirectories: ["/opt/lib"] },
    }), /explicit Linux GNU target/);
  }
});

Deno.test("pixi.fromLock emits the pixi_lock wire naming workspace inputs", () => {
  const locked = pixi.fromLock({ manifest: "pixi-manifest", lock: "pixi-lock", environment: "default" });
  assert.equal(locked.kind, "pixi_lock");
  assert.equal(locked.manifest, "pixi-manifest");
  assert.equal(locked.lock, "pixi-lock");
  assert.equal(locked.environment, "default");
  assert.match(locked.span.file, /workspace\.test\.ts$/);
  assert.throws(
    () => pixi.fromLock({ manifest: "", lock: "pixi-lock", environment: "default" }),
    /manifest must be a non-empty string/,
  );
});

Deno.test("a conda provider package materializes its prefix", () => {
  const py = pkg("python", {
    producer: provider(conda.environment({
      channels: ["conda-forge"],
      packages: { python: "3.12.*" },
    })),
    commands: { python: "bin/python" },
    target: linux,
    layout: { kind: "prefix_materialized" },
  });
  const ir = emit(workspace({ outputs: [py] }));
  const out = ir.workspace.outputs[0];
  assert.equal(out.layout.kind, "prefix_materialized");
  assert.equal(out.producer.kind, "provider");
  assert.equal(out.producer.provider.kind, "conda_environment");
  assert.deepEqual(out.producer.provider.packages, { python: "3.12.*" });
});

Deno.test("no import-order registry: repeated evals in one process emit identical IR", () => {
  function build(): WorkspaceValue {
    const bin = pkg("bin", {
      producer: provider(tarball("https://example.invalid/t.tar.gz")),
      commands: { t: "bin/t" },
      target: linux,
      layout: relocatable,
    });
    return workspace({ outputs: [bin] });
  }
  const first = emitWorkspaceIr(build(), facts);
  // interleave unrelated constructions and a second, different workspace
  kitchenSink();
  profile("unrelated", {});
  const second = emitWorkspaceIr(build(), facts);
  assert.equal(second, first, "same declarations, same bytes — no registry state");
});

Deno.test("constructed values are deeply frozen", () => {
  const out = task("tools", {
    steps: [exec({ argv: [lit("make")] })],
  });
  const step = out.ir.steps![0]!;
  assert.ok("command" in step && step.command.kind === "exec");
  const argv = step.command.argv;
  assert.throws(() => {
    (out.ir as { name: string }).name = "other";
  }, TypeError);
  assert.throws(() => {
    (argv as unknown[]).push(lit("x"));
  }, TypeError);

  const ws = kitchenSink();
  assert.throws(() => {
    (ws.ir.outputs as unknown[]).push(out.ir);
  }, TypeError);
});

Deno.test("stray objects and empty catalogs are rejected", () => {
  const tools = profile("tools", {});
  assert.throws(
    () => workspace({ outputs: [tools, {} as never] }),
    /outputs entries must be pkg\(\).* values — got "object"/,
  );
  assert.throws(
    () => emitWorkspaceIr(workspace({ outputs: [false, null, undefined] }), facts),
    /outputs must declare at least one output/,
  );
  assert.throws(
    () => emitWorkspaceIr({ __gripsack: "nope" } as never, facts),
    /emitWorkspaceIr expects a workspace\(\{\.\.\.\}\) value/,
  );
});

Deno.test("spans are mandatory: hand-built nodes without one are rejected", () => {
  const node = {
    name: "x",
    kind: "profile",
  };
  const fake = {
    __gripsack: "workspace",
    ir: { span: { file: "fake.ts", line: 1 }, outputs: [node] },
  } as unknown as WorkspaceValue;
  assert.throws(() => emitWorkspaceIr(fake, facts), /span/);

  // explicit span override works for factory wrappers
  const out = profile("x", {
    span: { file: "factory.ts", line: 7 },
  });
  const ir = emit(workspace({ outputs: [out], span: { file: "factory.ts", line: 3 } }));
  assert.equal(ir.workspace.span.file, "factory.ts");
  assert.equal(ir.workspace.outputs[0].span.line, 7);
});

Deno.test("enum and calendar boundaries reject out-of-grammar values", () => {
  assert.throws(() => daily("25:00"), /local "HH:MM"/);
  assert.throws(() => weekly("funday" as never, "10:00"), /weekday/);
  assert.throws(
    () => targetPlatform({ os: "windows" } as never),
    /os must be "linux"/,
  );
  for (const target of [
    { os: "macos", arch: "x86_64" },
    { os: "linux", arch: "aarch64" },
    { os: "linux", arch: "x86_64", abi: "darwin" },
  ]) {
    assert.throws(() => targetPlatform(target as never));
  }
});

