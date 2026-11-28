// A modern GCC as a project environment: the system compiler stays the
// default, and `grip run --repo <this repo> --env cpp -- g++ main.cpp` (or
// `grip shell cpp`) uses GCC 15 in whichever directory you call it from.
//
// The sysroot pins the glibc that compiled programs link against. Keep it at
// or above your host's glibc when that is ≥ 2.34: an older sysroot makes
// `g++` fail to link with "undefined reference to dladdr@GLIBC_2.2.5", and
// `grip check` warns (W301). Built binaries then need that glibc to run.
import {
  conda, defineWorkspace, environment, pkg, provider, targetPlatform, workspace,
} from "@gripsack/core";

const target = targetPlatform({ os: "linux", arch: "x86_64" });
const glibc = "2.39"; // Ubuntu 24.04

const toolchain = pkg("cpp-toolchain", {
  producer: provider(conda.environment({
    channels: ["conda-forge"],
    packages: { gcc: "15.*", gxx: "15.*", cmake: "*", ninja: "*", "sysroot_linux-64": `${glibc}.*` },
    systemRequirements: { libc: { family: "glibc", version: glibc }, linux: "4.18" },
  })),
  commands: { gcc: "bin/gcc", "g++": "bin/g++", cmake: "bin/cmake", ninja: "bin/ninja" },
  target,
  layout: { kind: "prefix_materialized" },
});

export default defineWorkspace(() => workspace({
  outputs: [toolchain, environment("cpp", { packages: ["cpp-toolchain"], target, env: { CC: "gcc", CXX: "g++" } })],
}));
