# syntax=docker/dockerfile:1
# Multi-stage musl static build (plan/0003 §4).
# rust:alpine's host triple IS x86_64-unknown-linux-musl, so plain
# `cargo build` already produces a static binary. rustls only — a
# dependency that drags in openssl is a bug (AGENTS.md hard rules).
#
# The grip binary stays musl-static; the e2e and tools stages run on glibc
# bases, where the static binary works fine.

# GNU Rust toolchain for the local-tools image (dependency audit and the
# installed-consumer smoke). Coupled to the musl builder/native CI toolchain
# by scripts/check_pins.py.
ARG GNU_RUST_IMAGE=rust:1.98.0@sha256:620dbcd124499c59e2406d3741574b5c5838cf9eb9656f0c3a03948f79b02959

# Digest-pinned (plan/0042 F): this manifest-list sha256 is the exact
# rust:alpine whose rustc is 1.98.0 (88d9e12ae 2026-08-18) — the same
# toolchain CI's native jobs pin via dtolnay/rust-toolchain. Tags move;
# digests do not. Updates are deliberate, proposed by scripts/check_pins.py
# (upstream-watch workflow). The historical multi-architecture index remains
# pinned; active qualification resolves only its linux/amd64 leaf.
FROM rust:alpine@sha256:a10e64dd139b7387337c7fbe8aca31b959b57b2fd4c8ae20a02cf1d6ea424dce AS builder
# plan/0057 D2/D3: one dev profile for every debug build in the image, so
# `cargo test`, clippy and the e2e binary share one set of dependency
# artifacts (opt-level 1 keeps e2e launches from paying unoptimized hashing;
# assertions and overflow checks stay on, as in a plain dev build). 8 jobs
# on the 32-core / 30 GiB worker: the qualification gates run one at a
# time, and 8 bounds worst-case rustc memory well inside the VM (plan/0057 D3).
# Cargo's registry and the target directories are BuildKit cache mounts
# (plan/0057 D1): third-party crates compile once per profile and never
# enter an image layer; workspace crates are always rebuilt (fresh mtimes).
ENV CARGO_BUILD_JOBS=8 \
    CARGO_PROFILE_DEV_OPT_LEVEL=1 \
    CARGO_PROFILE_DEV_DEBUG_ASSERTIONS=true \
    CARGO_PROFILE_DEV_OVERFLOW_CHECKS=true
RUN apk add --no-cache musl-dev make git curl xz \
    && rustup component add clippy rustfmt
# cargo-auditable embeds the dependency tree into the release binary
# (plan/0022) — the SBOM travels with grip. Prebuilt + sha256-pinned:
# from-source tool installs break on new toolchains (the cargo-audit
# lesson, audit.yml). Debug/e2e builds stay plain cargo.
ARG CARGO_AUDITABLE_VERSION=0.7.5
RUN set -e; \
    arch="$(uname -m)"; \
    case "$arch" in \
      x86_64)  sha=3374daaf153e6f82028add5e4bf7cc2deab46537dee24f20be80df831193aeb4 ;; \
      aarch64) sha=35d90cee9648037eaa4c1a2649fdca9d1b9a9997b972d37be7f8629139ba1294 ;; \
      *) echo "unsupported arch: $arch" >&2; exit 1 ;; \
    esac; \
    curl -fsSL -o /tmp/ca.tar.xz "https://github.com/rust-secure-code/cargo-auditable/releases/download/v${CARGO_AUDITABLE_VERSION}/cargo-auditable-${arch}-unknown-linux-musl.tar.xz"; \
    echo "$sha  /tmp/ca.tar.xz" | sha256sum -c -; \
    mkdir -p /tmp/ca && tar -xJf /tmp/ca.tar.xz -C /tmp/ca; \
    mv /tmp/ca/*/cargo-auditable /usr/local/bin/cargo-auditable; \
    rm -rf /tmp/ca /tmp/ca.tar.xz
WORKDIR /app
COPY scripts/touch_changed.sh /usr/local/bin/touch-changed
RUN chmod +x /usr/local/bin/touch-changed
COPY Cargo.toml Cargo.lock ./
COPY crates ./crates
# Fuzzing shares Cargo.lock with production, including decoder dependencies.
COPY fuzz ./fuzz

# Tauten 2.0 compiler-backed MIR/HIR gate (D-0012; docs/spec/architecture.md,
# #498, #804, #853): checks every workspace crate against `tauten.v2.toml`
# (pure-ring effect budgets, inward component boundaries, JoinHandle drops,
# panicking extern "C" exports) and runs `tests/tauten-planted/` to prove the
# gate is live. Pinned by immutable GHCR image digest.
FROM ghcr.io/tauten-dev/tauten-cli:v2.11.0@sha256:b3166400bdc7cc359869c452a83779d47627450d00e804c52bb73a0e675bb1a4 AS tauten
WORKDIR /app
COPY scripts/touch_changed.sh /usr/local/bin/touch-changed
RUN chmod +x /usr/local/bin/touch-changed
COPY Cargo.toml Cargo.lock tauten.v2.toml tauten-persisted.lock ./
COPY crates ./crates
COPY fuzz ./fuzz
COPY tests/tauten-planted ./tests/tauten-planted
RUN --mount=type=cache,id=gripsack-tauten-cargo-registry,target=/root/.cargo/registry \
    --mount=type=cache,id=gripsack-tauten-v2-11-target,target=/app/target/tauten-v2-11,sharing=locked \
    touch-changed --prepare /app/target/tauten-v2-11/.src-hashes \
        --trigger Cargo.toml --trigger Cargo.lock --trigger tauten.v2.toml --trigger tauten-persisted.lock \
        -- crates fuzz \
    && cargo-tauten check --target-dir /app/target/tauten-v2-11 \
    && touch-changed --commit /app/target/tauten-v2-11/.src-hashes \
    && touch /tmp/tauten-ok
RUN --mount=type=cache,id=gripsack-tauten-cargo-registry,target=/root/.cargo/registry \
    --mount=type=cache,id=gripsack-tauten-planted-v2-11-target,target=/app/target/tauten-planted-v2-11,sharing=locked \
    sh -c 'cd /app/tests/tauten-planted && touch-changed --prepare /app/target/tauten-planted-v2-11/.src-hashes -- . && status=0; cargo-tauten check --json --target-dir /app/target/tauten-planted-v2-11 > /tmp/planted.json || status=$?; touch-changed --commit /app/target/tauten-planted-v2-11/.src-hashes; printf "%s\n" "$status" > /tmp/planted.status'

# Cargo fingerprints local crates by source mtime. The target directories are
# shared cache mounts (plan/0057 D1) and BuildKit reuses COPY layers with their
# original mtimes, so another branch's newer build of the same crate could
# look fresh. `touch-changed` (#865) hashes local sources against a stamp in
# the target cache mount and bumps mtimes only for added/changed/deleted files,
# so unchanged crates reuse cached artifacts across edits and `test` -> `bin`
# while branch switches never reuse stale builds.
# The target mounts are `sharing=locked`: two gates (or two branches) building
# at once used to write the same target directory concurrently, which produced
# spurious failures and could let a gate run another build's binaries. Locked
# mounts serialize the cargo steps instead (and cap peak memory at one cargo).
FROM builder AS test
COPY tools/conda-helper ./tools/conda-helper
RUN apk add --no-cache python3 build-base cmake perl linux-headers xz-dev bzip2-dev zstd-dev
# The recorded corpora the kernel's conformance tests read (SEL-8, TREE-4).
COPY tests ./tests
# The completeness basis, which crates/gripsack/tests/basis.rs includes.
COPY docs/basis ./docs/basis
# Tauten 2.0 MIR/HIR gate stamps from the `tauten` stage above.
COPY --from=tauten /tmp/tauten-ok /tmp/planted.json /tmp/planted.status /tmp/tauten/
RUN --mount=type=cache,id=gripsack-cargo-registry,target=/usr/local/cargo/registry \
    --mount=type=cache,id=gripsack-target-dev,target=/app/target,sharing=locked \
    touch-changed --prepare /app/target/.src-hashes-test \
        --trigger Cargo.toml --trigger Cargo.lock -- crates \
    && cargo fmt --check \
    && cargo clippy --locked --workspace --all-targets -- -D warnings \
    && cargo test --locked \
    && touch-changed --commit /app/target/.src-hashes-test /app/target/.src-hashes-bin
# The optional installer has its own dependency lock, but not an optional gate.
RUN --mount=type=cache,id=gripsack-cargo-registry,target=/usr/local/cargo/registry \
    --mount=type=cache,id=gripsack-target-dev,target=/app/target,sharing=locked \
    touch-changed --prepare /app/target/.src-hashes-conda-test \
        --trigger crates/gripsack-engine/src/fetch/conda/protocol.rs -- tools/conda-helper \
    && cargo fmt --manifest-path tools/conda-helper/Cargo.toml --all --check \
    && CARGO_TARGET_DIR=/app/target cargo clippy --locked --manifest-path tools/conda-helper/Cargo.toml --all-targets -- -D warnings \
    && CARGO_TARGET_DIR=/app/target cargo test --locked --manifest-path tools/conda-helper/Cargo.toml --all-targets \
    && touch-changed --commit /app/target/.src-hashes-conda-test /app/target/.src-hashes-conda-bin
# CI-only script and spec changes must not invalidate Rust compilation layers.
# check_architecture.py verifies `tauten.v2.toml` and the Cargo manifests.
COPY tauten.v2.toml ./
COPY scripts ./scripts
COPY docs/spec ./docs/spec
RUN --mount=type=cache,id=gripsack-cargo-registry,target=/usr/local/cargo/registry \
    python3 scripts/check_architecture.py --self-check --resolved-manifest tools/conda-helper/Cargo.toml
# The Tauten 2.0 gate is live: `tests/tauten-planted/` plants violations of
# TAU-E001 (direct + transitive), TAU-M002, TAU-M004, TAU-M005, TAU-A020 and TAU-U003, and the
# pinned `cargo-tauten` in the `tauten` stage must have reported exactly those.
RUN python3 scripts/tauten_planted.py --from-result /tmp/tauten/planted.json /tmp/tauten/planted.status
# Specs, claims, proofs, tests and module headers agree (docs/spec/README.md).
COPY proofs ./proofs
COPY e2e ./e2e
COPY models ./models
RUN python3 scripts/check_spec.py --self-check

# The e2e binary: the builder's dev profile (assertions, overflow checks and
# fault controls on, opt-level 1), built in the same target cache as the
# `test` stage so the dependency tree is shared. The copy outside the cache
# mount omits only debugger metadata.
# The Conda helper is built beside it, in the same profile, from this
# checkout: a debug `grip` runs the helper `GRIPSACK_CONDA_HELPER` names
# without its pin, so the e2e Conda tests need neither the network nor a
# helper whose pin matches these sources.
FROM builder AS bin
RUN apk add --no-cache binutils build-base cmake perl linux-headers xz-dev bzip2-dev zstd-dev
COPY tools/conda-helper ./tools/conda-helper
RUN --mount=type=cache,id=gripsack-cargo-registry,target=/usr/local/cargo/registry \
    --mount=type=cache,id=gripsack-target-dev,target=/app/target,sharing=locked \
    touch-changed --prepare /app/target/.src-hashes-bin \
        --trigger Cargo.toml --trigger Cargo.lock -- crates \
    && touch-changed --prepare /app/target/.src-hashes-conda-bin \
        --trigger crates/gripsack-engine/src/fetch/conda/protocol.rs -- tools/conda-helper \
    && cargo build --locked -p gripsack \
    && CARGO_TARGET_DIR=/app/target cargo build --locked --manifest-path tools/conda-helper/Cargo.toml \
    && touch-changed --commit /app/target/.src-hashes-bin \
    && touch-changed --commit /app/target/.src-hashes-conda-bin \
    && mkdir -p /app/e2e-bin \
    && objcopy --strip-debug /app/target/debug/grip /app/e2e-bin/grip \
    && objcopy --strip-debug /app/target/debug/gripsack-conda /app/e2e-bin/gripsack-conda

# E2E flow tests: the real (musl-static) binary against a fake release host,
# offline, in a sandboxed HOME. Base is glibc so the harness can build native
# fixtures; the harness is pytest.
FROM python:3.13-slim@sha256:9d2e5553305c7c7b0097999bb17187c69b921ccd6bc9d40e4bb5ebe652c00285 AS e2e
WORKDIR /app
# git: trust; curl/OpenSSL: local TLS fixtures; cc/libc: native loader/static fixtures.
RUN apt-get update -qq && apt-get install -y -qq --no-install-recommends git curl build-essential openssl libc-bin cmake ninja-build clangd zsh fish \
    && rm -rf /var/lib/apt/lists/*
# uv pinned to PyPI-published wheel digests (plan/0042 F) — official
# metadata, no guessed checksums; refreshed deliberately by
# scripts/check_pins.py. --require-hashes makes the digests the gate.
# Keep the upstream wheel identities; active qualification is Linux x86_64.
ARG UV_VERSION=0.12.10
RUN printf 'uv==%s --hash=sha256:f7d6248ad9f2d282fea795f248da8fa666ab382df50d8385bd98e01049440a0c --hash=sha256:bd0afae6918795c6a61a649e64d735e339f3d62f8310235da6f19eb3f66f323b\n' "$UV_VERSION" > /tmp/uv.req \
    && pip install --no-cache-dir --no-deps --require-hashes -r /tmp/uv.req \
    && uv --version \
    && rm -f /tmp/uv.req
# The previous release, for e2e/test_old_reader.py (D-0103): its published
# archive, pinned by SHA-256 (the `.sha256` sidecar of core-v1.0.4). Fetched
# here, so the suite itself stays offline.
ARG GRIPSACK_OLD_VERSION=1.0.4
ARG GRIPSACK_OLD_SHA256=86366dec823aaa60f2aff42d94fc6a06d4dfe6d3b89c7b2701930f205abf8e25
ADD --checksum=sha256:${GRIPSACK_OLD_SHA256} https://github.com/gripsack-dev/gripsack/releases/download/core-v${GRIPSACK_OLD_VERSION}/gripsack-${GRIPSACK_OLD_VERSION}-x86_64-unknown-linux-musl.tar.gz /tmp/grip-old.tgz
RUN mkdir -p /opt/grip-old \
    && tar -xzf /tmp/grip-old.tgz -C /opt/grip-old --strip-components=1 \
    && rm /tmp/grip-old.tgz \
    && /opt/grip-old/grip --version | grep -q "^grip ${GRIPSACK_OLD_VERSION}\b"
ENV GRIPSACK_OLD_BINARY=/opt/grip-old/grip
COPY --from=bin /app/e2e-bin/grip /usr/local/bin/grip
COPY --from=bin /app/e2e-bin/gripsack-conda /usr/local/libexec/gripsack-conda
COPY e2e/pyproject.toml e2e/uv.lock ./e2e/
RUN cd e2e && uv sync --locked
COPY e2e ./e2e
# test_documented_examples.py runs the gripsack.toml examples of these (CLI-6).
COPY README.md ./README.md
COPY docs/spec ./docs/spec
COPY docs/rfcs/2026-12-04-gripsack-0-7.md ./docs/rfcs/
COPY install.sh ./install.sh
COPY scripts ./scripts
ENV GRIPSACK_E2E_IN_DOCKER=1
# plan/0057 D4: pytest-xdist workers; every test is sandboxed under its own
# tmp_path and fixture servers bind port 0. Override with -e for other hosts.
ENV PYTEST_XDIST_AUTO_NUM_WORKERS=6
ENV GRIPSACK_BIN=/usr/local/bin/grip
WORKDIR /app/e2e
CMD ["uv", "run", "--locked", "--no-sync", "pytest", "-n", "auto", "--durations=25"]

# Nonpublishing local qualification tools. Tool bytes are immutable; dependency
# audits deliberately fetch the current advisory database and retain its revision.
FROM ${GNU_RUST_IMAGE} AS local-rust-tools
FROM e2e AS local-tools
COPY --from=local-rust-tools /usr/local/rustup /usr/local/rustup
COPY --from=local-rust-tools /usr/local/cargo /usr/local/cargo
ENV RUSTUP_HOME=/usr/local/rustup CARGO_HOME=/usr/local/cargo
ENV PATH="/app/e2e/.venv/bin:/usr/local/cargo/bin:$PATH"
RUN apt-get update -qq && apt-get install -y -qq --no-install-recommends \
    file binutils zstd bzip2 xz-utils ca-certificates \
    && rm -rf /var/lib/apt/lists/*
ARG LOCAL_AUDIT_VERSION=0.22.2
ARG LOCAL_AUDIT_SHA256=7fb9497f8594b389e5fce5ef9b92db08432996895b2e0c5a0167a69ed445c428
ADD --checksum=sha256:${LOCAL_AUDIT_SHA256} https://github.com/rustsec/rustsec/releases/download/cargo-audit/v${LOCAL_AUDIT_VERSION}/cargo-audit-x86_64-unknown-linux-musl-v${LOCAL_AUDIT_VERSION}.tgz /tmp/audit.tgz
RUN tar -xzf /tmp/audit.tgz -C /usr/local/bin --strip-components=1 \
    "cargo-audit-x86_64-unknown-linux-musl-v${LOCAL_AUDIT_VERSION}/cargo-audit" \
    && rm /tmp/audit.tgz
WORKDIR /app
COPY . .
# Qualification checkouts are mode 700 (umask 077) and COPY keeps modes; the
# package and smoke steps run as the host uid, so make the source readable.
RUN chmod -R a+rX /app

# Native helper tooling; the source is mounted read-only at canonical /src.
# Default packaging builds once with pin/license/protocol checks; two independent
# target directories are used only for explicitly requested reproducibility.
FROM builder AS local-helper
RUN apk add --no-cache python3 build-base binutils cmake perl linux-headers \
    xz-dev bzip2-dev zstd-dev

# Stripped release binary with its embedded SBOM. Static linkage, the SBOM and
# the version are verified on the packaged bytes by scripts/release.py verify.
FROM builder AS release
# The release target directory is its own cache mount (plan/0057 D1): the
# dependency tree is reused between releases, gripsack's crates are rebuilt,
# and the binary is copied out of the mount so the image carries it.
RUN --mount=type=cache,id=gripsack-cargo-registry,target=/usr/local/cargo/registry \
    --mount=type=cache,id=gripsack-target-release,target=/app/target,sharing=locked \
    touch-changed --prepare /app/target/.src-hashes-release \
        --trigger Cargo.toml --trigger Cargo.lock -- crates \
    && cargo auditable build --release --locked -p gripsack \
    && touch-changed --commit /app/target/.src-hashes-release \
    && strip target/release/grip \
    && mkdir -p /app/release-bin \
    && cp target/release/grip /app/release-bin/grip

# Fuzz builds share the core compiler. Select its installed version explicitly:
# +stable may provision a newer release even inside a digest-pinned image.
FROM builder AS fuzz
RUN apk add --no-cache bubblewrap python3 g++
COPY scripts ./scripts
ENV FUZZ_TOOLCHAIN=1.98.0
CMD ["sh", "scripts/check_fuzz.sh"]

# The model gate (D-0014): TLC over models/*.tla through scripts/check_models.sh.
# The protocols must pass and every configuration under models/mutants/ must be
# rejected for the property it names. tla2tools is the stable release, pinned
# by checksum; the base image is pinned by digest like the rest. TLC runs while
# the image builds, so no run debris reaches the checkout.
FROM eclipse-temurin:21-jre@sha256:7a65df4b22d2de92d4e04056e884f3b9122d70b21e2847fd66084278bd0ce037 AS model
ARG TLA_TOOLS_VERSION=1.7.4
ARG TLA_TOOLS_SHA256=936a262061c914694dfd669a543be24573c45d5aa0ff20a8b96b23d01e050e88
ADD --checksum=sha256:${TLA_TOOLS_SHA256} https://github.com/tlaplus/tlaplus/releases/download/v${TLA_TOOLS_VERSION}/tla2tools.jar /tla/tla2tools.jar
WORKDIR /work
COPY models ./models
COPY scripts/check_models.sh ./scripts/check_models.sh
RUN sh scripts/check_models.sh /tla/tla2tools.jar

# Shipping image: just the binary.
FROM scratch AS ship
COPY --from=release /app/release-bin/grip /grip
ENTRYPOINT ["/grip"]
