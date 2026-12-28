# syntax=docker/dockerfile:1
# The Lean 4 proof gate over the Charon/Aeneas translation of
# crates/gripsack-kernel (docs/spec/architecture.md, #853, #804).
#
# Built directly on the digest-pinned Tauten 2.0 Lean toolchain image
# (Lean 4.35, Charon, Aeneas, prebuilt mathlib/Aeneas oleans, cargo-tauten,
# tauten-driver). Nothing is built from source here.
#
#   docker compose --profile proofs run --build --rm proofs   # the gate
#   sh proofs/refresh.sh                                      # regenerate proofs/Extracted/

FROM ghcr.io/tauten-dev/tauten-lean:v2.0.1@sha256:651be5228fc22257b41b10446f726d9fc6bd41fda5471e63e324686c28831ad6 AS gate
ENV CI=1

# TautenMachine proof libraries from the pinned v2.0.1 tag (#853, #804):
# Machine, Total, and in-Lean Calibrate. Fetched by immutable SHA-256 at
# image build so the offline gate needs no network access.
ARG TAUTEN_COMMIT=67465348670e9695f2995c399c7aeb0149eb6242
ADD --checksum=sha256:abcafb7dfc13e9292b584ae6742ef838823ecc077297916e443aec78ddd0abf1 https://raw.githubusercontent.com/tauten-dev/tauten/${TAUTEN_COMMIT}/lean/tauten-machine/TautenMachine/Machine.lean /opt/tauten/proofs/Tauten/Machine.lean
ADD --checksum=sha256:7c1b7b7be383976b1f47e1506d7ff51a78c74e160ca537e0d739e98bf73a010d https://raw.githubusercontent.com/tauten-dev/tauten/${TAUTEN_COMMIT}/lean/tauten-machine/TautenMachine/Total.lean /opt/tauten/proofs/Tauten/Total.lean
ADD --checksum=sha256:2b000398a7232c6d3fd2ec3bd0ba00284ac9cce326b4a451727b3f797d5fc85a https://raw.githubusercontent.com/tauten-dev/tauten/${TAUTEN_COMMIT}/lean/tauten-machine/TautenMachine/Calibrate.lean /opt/tauten/proofs/Tauten/Calibrate.lean
ADD --checksum=sha256:bb23cea06c1a4f205b5f6e2d4ecc5ff1c1ebf15829706f1fe366424d0919e9be https://raw.githubusercontent.com/tauten-dev/tauten/${TAUTEN_COMMIT}/LICENSE /opt/tauten/LICENSE

WORKDIR /work/repo
COPY Cargo.toml ./Cargo.toml
COPY crates/gripsack-kernel ./crates/gripsack-kernel
COPY proofs ./proofs
# Reuse the prebuilt mathlib/Aeneas packages from /work/proofs/.lake/packages
# so `lake build` inside the gate runs completely offline.
RUN mkdir -p /work/repo/proofs/.lake \
    && ln -s /work/proofs/.lake/packages /work/repo/proofs/.lake/packages

CMD ["cargo-tauten", "proofs"]
