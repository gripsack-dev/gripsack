/** Immutable exec/runBash commands, typed arguments and dedent maps. */

import { rejectUnknownFields } from "../fields.ts";
import { DiagnosticError, diagnosticCodes, errorAt } from "../diagnostic.ts";
import type { Span } from "../span.ts"
import type {
  BashBody,
  ExecSpec,
  RunBashSpec,
  WorkspaceArg,
  WorkspaceArtifactRef,
  WorkspaceExecCommand,
  WorkspaceHostPath,
  WorkspaceLiteral,
  WorkspacePackageCommand,
  WorkspacePath,
  WorkspaceRunBashCommand,
  WorkspaceProductionPath,
} from "./ir.ts";
import {
  asArg,
  asAuthoredEnv,
  asName,
  asPath,
  asRecord,
  asSelector,
  asSpan,
  asSha256,
  freezeDeep,
  nodeSpan,
} from "./validate.ts";

/** A literal string — valid as an argv/env argument or a cwd path. */
export function lit(value: string): WorkspaceLiteral {
  if (typeof value !== "string") throw new Error("lit(value) must be a string");
  return freezeDeep({ kind: "literal", value });
}

/** A structured reference to `<selector>` inside `<output>`'s artifact,
 * valid in argv, command/environment env values and cwd. Since core 0.56,
 * release/platform placeholders use that output's lock, not the caller's.
 * `.` selects the whole artifact; normalized relative selectors and their
 * expansions must stay inside it. `lit()` values and shell bodies stay literal. */
export function artifact(output: string, selector: string): WorkspaceArtifactRef {
  return freezeDeep({
    kind: "artifact",
    output: asName(output, "artifact(output)"),
    selector: asSelector(selector, "artifact(selector)"),
  });
}

/** Select the immutable check subject. For package-subject checks, core 0.56+
 * binds release/platform placeholders to that package's lock. An attached file
 * check still permits only `sourcePath(".")`; it has no child namespace. */
export function sourcePath(selector = "."): WorkspaceProductionPath {
  return freezeDeep({ kind: "source", selector: asSelector(selector, "sourcePath(selector)") });
}

/** Select writable staging, never an arbitrary live host destination. */
export function outputPath(selector = "."): WorkspaceProductionPath {
  return freezeDeep({ kind: "output", selector: asSelector(selector, "outputPath(selector)") });
}

/** A host filesystem path (command cwd only — never an argv value). */
export function hostPath(path: string): WorkspaceHostPath {
  return freezeDeep({ kind: "host", path: asName(path, "hostPath(path)") });
}

/** A command provided by a declared package: `packageCommand("bash",
 *  "bash")` names the `bash` command of the `bash` package output. */
export function packageCommand(pkg: string, command: string, sha256?: string): WorkspacePackageCommand {
  return freezeDeep({
    kind: "package_command",
    package: asName(pkg, "packageCommand(package)"),
    command: asName(command, "packageCommand(command)"),
    ...(sha256 !== undefined ? { sha256: asSha256(sha256, "packageCommand(sha256)") } : {}),
  });
}

/** Fluent exec authoring; each method returns a new immutable branch.
 *  `build()` uses the same normalization as object-form `exec({ argv })`. */
export interface ExecBuilder {
  arg(value: WorkspaceArg): ExecBuilder;
  env(name: string, value: WorkspaceArg | string): ExecBuilder;
  cwd(path: WorkspacePath): ExecBuilder;
  build(): WorkspaceExecCommand;
}

function execBuilder(spec: ExecSpec): ExecBuilder {
  return Object.freeze({
    arg(value: WorkspaceArg): ExecBuilder {
      const arg = freezeDeep(asArg(value, "exec(...).arg"));
      return execBuilder({ ...spec, argv: [...spec.argv, arg] });
    },
    env(name: string, value: WorkspaceArg | string): ExecBuilder {
      const key = asName(name, "exec(...).env(name)");
      const entry = asAuthoredEnv({ [key]: value }, "exec(...).env")!;
      return execBuilder({ ...spec, env: { ...spec.env, ...freezeDeep(entry) } });
    },
    cwd(path: WorkspacePath): ExecBuilder {
      return execBuilder({ ...spec, cwd: freezeDeep(asPath(path, "exec(...).cwd")) });
    },
    build(): WorkspaceExecCommand {
      return exec(spec);
    },
  });
}

/** Direct argv execution: object form or an immutable fluent builder.
 *  Only typed arguments cross the argv/env boundary, never shell text. */
export function exec(spec: ExecSpec): WorkspaceExecCommand;
export function exec(program: WorkspaceArg): ExecBuilder;
export function exec(spec: ExecSpec | WorkspaceArg): WorkspaceExecCommand | ExecBuilder {
  const what = "exec(...)";
  const value = asRecord(spec, what);
  if (value.kind !== undefined) {
    const program = freezeDeep(asArg(spec, `${what}: program`));
    return execBuilder({ argv: [program], span: nodeSpan(undefined, what) });
  }
  rejectUnknownFields(what, value, ["argv", "env", "cwd", "span"]);
  const fields = spec as ExecSpec;
  if (!Array.isArray(fields.argv) || fields.argv.length === 0) throw new Error(`${what}: argv must contain an executable argument`);
  const span = nodeSpan(fields.span, what);
  const argv = fields.argv.map((a, i) => asArg(a, `${what}: argv[${i}]`));
  const env = asAuthoredEnv(fields.env, `${what}: env`);
  const node: WorkspaceExecCommand = {
    kind: "exec",
    span,
    argv,
    ...(env ? { env } : {}),
    ...(fields.cwd !== undefined ? { cwd: asPath(fields.cwd, `${what}: cwd`) } : {}),
  };
  return freezeDeep(node);
}

function commonPrefix(a: string, b: string): string {
  let i = 0;
  while (i < a.length && i < b.length && a[i] === b[i]) i++;
  return a.slice(0, i);
}

/** Dedent a leading-newline body and map every generated line back to
 *  its source line (A1-06): the core's diagnostics point at the
 *  user's file, not at the dedented script. */
function dedent(body: string, span: Span): { text: string; lineMap?: number[] } {
  if (!body.startsWith("\n")) {
    if (!body.includes("\n")) return { text: body };
    return { text: body, lineMap: body.split("\n").map((_, i) => span.line + i) };
  }
  const lines = body.split("\n");
  const start = 1; // the leading newline itself
  let end = lines.length;
  if (end > start && lines[end - 1]!.trim() === "") end -= 1;
  const kept = lines.slice(start, end);
  let prefix: string | undefined;
  for (const l of kept) {
    if (l.trim() === "") continue;
    const ws = l.match(/^[ \t]*/)![0];
    prefix = prefix === undefined ? ws : commonPrefix(prefix, ws);
  }
  const cut = prefix?.length ?? 0;
  return {
    text: kept.map((l) => l.slice(cut)).join("\n"),
    lineMap: kept.map((_, i) => span.line + start + i),
  };
}

/** Decode one tagged template literal shared by `bash` and `sh`: reject
 *  JavaScript substitutions and keep raw shell bytes except template
 *  delimiters (\` and \${) and their preceding escape pairs. */
function literalTemplate(tag: string, parts: TemplateStringsArray, values: readonly unknown[]): { text: string; span: Span } {
  const span = nodeSpan(undefined, `${tag}\`...\``);
  if (values.length !== 0 || parts.raw.length !== 1) {
    const before = parts.raw[0] ?? "";
    const line = span.line + before.split("\n").length - 1;
    throw new DiagnosticError({
      code: diagnosticCodes.invalidWorkspaceValue,
      severity: "error",
      message: `${tag}: JavaScript interpolation is not a literal ${tag === "sh" ? "shell" : "Bash"} body`,
      labels: [{ span: { file: span.file, line }, note: "interpolation rejected here" }],
      help: "pass dynamic values through typed env/argv bindings",
    });
  }
  // At a template delimiter, JS requires 2n+1 backslashes to author n
  // literal backslashes plus the delimiter. Elsewhere retain raw shell bytes.
  const text = parts.raw[0]!.replace(/(\\+)(`|\$\{)/g, (match, slashes: string, delimiter: string) =>
    slashes.length % 2 === 1 ? slashes.slice(0, (slashes.length - 1) / 2) + delimiter : match
  );
  return { text, span: freezeDeep(span) };
}

/** Literal Bash authoring. JavaScript substitutions are never command
 * bindings: use typed env values instead. Decode template delimiters
 * (\` and \${) and their preceding escape pairs, not shell escapes. */
export function bash(parts: TemplateStringsArray, ...values: never[]): BashBuilder {
  const { text, span } = literalTemplate("bash", parts, values);
  return Object.freeze(new LiteralBash(text, span));
}

/** The host POSIX shell `sh` runs by default: an absolute, declared path,
 *  never a PATH lookup (A1-03). */
export const HOST_SH = "/bin/sh";

/** POSIX strict options for `sh` bodies. POSIX sh has no `pipefail`
 *  (dash rejects `-o pipefail`), so only `-e -u` are fixed. */
export const SH_OPTIONS = Object.freeze(["-e", "-u"] as const);

/** Literal POSIX shell authoring (RFC 0059 step 4). The body runs as
 *  `/bin/sh -e -u -c <body> gripsack-sh`, or under `.with(packageCommand(...))`
 *  when pinned. Same literal rules as `bash`: no interpolation, typed
 *  `.env()` bindings, dedented multiline bodies. Lowers to an `exec`. */
export function sh(parts: TemplateStringsArray, ...values: never[]): ShBuilder {
  const { text, span } = literalTemplate("sh", parts, values);
  return shBuilder({ text, span, interpreter: freezeDeep(lit(HOST_SH)) });
}

/** Immutable `sh` authoring; each method returns a new branch. */
export interface ShBuilder {
  /** Pin the interpreter to a declared package command instead of /bin/sh. */
  with(command: WorkspacePackageCommand): ShBuilder;
  env(name: string, value: WorkspaceArg | string): ShBuilder;
  cwd(path: WorkspacePath): ShBuilder;
  build(): WorkspaceExecCommand;
}

interface ShSpec {
  readonly text: string;
  readonly span: Span;
  readonly interpreter: WorkspaceArg;
  readonly env?: Record<string, WorkspaceArg>;
  readonly cwd?: WorkspacePath;
}

function shBuilder(spec: ShSpec): ShBuilder {
  return Object.freeze({
    with(command: WorkspacePackageCommand): ShBuilder {
      const pin = asArg(command, "sh`...`.with");
      if (pin.kind !== "package_command") {
        throw errorAt(
          diagnosticCodes.badWorkspaceContext,
          "sh`...`.with requires a declared packageCommand — the default interpreter is /bin/sh; ambient shells are never discovered (A1-03)",
          spec.span,
          "shell literal declared here",
        );
      }
      return shBuilder({ ...spec, interpreter: freezeDeep(pin) });
    },
    env(name: string, value: WorkspaceArg | string): ShBuilder {
      const key = asName(name, "sh`...`.env(name)");
      const entry = asAuthoredEnv({ [key]: value }, "sh`...`.env")!;
      return shBuilder({ ...spec, env: { ...spec.env, ...freezeDeep(entry) } });
    },
    cwd(path: WorkspacePath): ShBuilder {
      return shBuilder({ ...spec, cwd: freezeDeep(asPath(path, "sh`...`.cwd")) });
    },
    build(): WorkspaceExecCommand {
      // IR10 has no shell command kind for a host interpreter; lower to the
      // exact argv the core already admits. IR11 (#322) adds a line map.
      const { text } = dedent(spec.text, spec.span);
      return exec({
        argv: [
          spec.interpreter,
          ...SH_OPTIONS.map((option) => lit(option)),
          lit("-c"),
          lit(text),
          lit("gripsack-sh"),
        ],
        ...(spec.env ? { env: spec.env } : {}),
        ...(spec.cwd !== undefined ? { cwd: spec.cwd } : {}),
        span: spec.span,
      });
    },
  });
}

/** A literal Bash body run under a pinned package interpreter. The
 *  command is a DESCRIPTION; the enclosing task/check/hook
 *  admits the execution context. */
export function runBash(spec: RunBashSpec): WorkspaceRunBashCommand {
  const what = "runBash(...)";
  asRecord(spec, what);
  rejectUnknownFields(what, spec, ["body", "interpreter", "env", "cwd", "span"]);
  const span = nodeSpan(spec.span, what);
  let body: string;
  let bodySpan: Span;
  if (typeof spec.body === "string") {
    body = spec.body;
    bodySpan = span;
    if (body.includes("\n")) {
      throw errorAt(
        diagnosticCodes.invalidWorkspaceValue,
        `${what}: multiline body needs bash\`...\` to preserve original source lines`,
        span,
        "body declared here",
      );
    }
  } else {
    const source = asRecord(spec.body, `${what}: body`);
    rejectUnknownFields(`${what}: body`, source, ["text", "span"]);
    if (typeof source.text !== "string") throw new Error(`${what}: body.text must be a string`);
    body = source.text;
    bodySpan = asSpan(source.span, `${what}: body`);
  }
  const interpreter = asArg(spec.interpreter, `${what}: interpreter`);
  if (interpreter.kind !== "package_command") {
    throw errorAt(
      diagnosticCodes.badWorkspaceContext,
      `${what}: interpreter must be a pinned packageCommand("<package>", "<command>") — ` +
        `ambient host shells are never discovered (A1-03)`,
      span,
      "interpreter declared here",
    );
  }
  const { text, lineMap } = dedent(body, bodySpan);
  const env = asAuthoredEnv(spec.env, `${what}: env`);
  const node: WorkspaceRunBashCommand = {
    kind: "run_bash",
    span,
    interpreter,
    options: ["-e", "-u", "-o", "pipefail"],
    body: text,
    ...(env ? { env } : {}),
    ...(spec.cwd !== undefined ? { cwd: asPath(spec.cwd, `${what}: cwd`) } : {}),
    ...(lineMap ? { line_map: lineMap } : {}),
  };
  return freezeDeep(node);
}

/** Literal text is usable in object form; bind an interpreter for fluent form. */
export interface BashBuilder extends BashBody {
  interpreter(command: WorkspacePackageCommand): BashCommandBuilder;
}

class LiteralBash implements BashBuilder {
  constructor(readonly text: string, readonly span: Span) {}

  interpreter(command: WorkspacePackageCommand): BashCommandBuilder {
    const pin = asArg(command, "bash`...`.interpreter");
    if (pin.kind !== "package_command") {
      throw errorAt(
        diagnosticCodes.badWorkspaceContext,
        "bash`...`.interpreter requires a declared packageCommand — ambient host shells are never discovered (A1-03)",
        this.span,
        "Bash literal declared here",
      );
    }
    return bashCommandBuilder({
      interpreter: freezeDeep(pin),
      body: { text: this.text, span: this.span },
      span: this.span,
    });
  }
}

/** Immutable Bash command authoring after a literal body is supplied. */
export interface BashCommandBuilder {
  env(name: string, value: WorkspaceArg | string): BashCommandBuilder;
  cwd(path: WorkspacePath): BashCommandBuilder;
  build(): WorkspaceRunBashCommand;
}

function bashCommandBuilder(spec: RunBashSpec): BashCommandBuilder {
  return Object.freeze({
    env(name: string, value: WorkspaceArg | string): BashCommandBuilder {
      const key = asName(name, "bash`...`.env(name)");
      const entry = asAuthoredEnv({ [key]: value }, "bash`...`.env")!;
      return bashCommandBuilder({ ...spec, env: { ...spec.env, ...freezeDeep(entry) } });
    },
    cwd(path: WorkspacePath): BashCommandBuilder {
      return bashCommandBuilder({ ...spec, cwd: freezeDeep(asPath(path, "bash`...`.cwd")) });
    },
    build(): WorkspaceRunBashCommand {
      return runBash(spec);
    },
  });
}
