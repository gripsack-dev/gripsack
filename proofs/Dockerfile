# syntax=docker/dockerfile:1
# The Lean 4 proof gate over the Charon/Aeneas translation of
# crates/gripsack-kernel (docs/spec/architecture.md, #853, #804).
#
# Built directly on the digest-pinned Tauten 2.0 Lean toolchain image
# (Lean 4.35, Charon, Aeneas, prebuilt mathlib/Aeneas/TautenMachine oleans at
# /opt/tauten-machine, cargo-tauten, tauten-driver). Nothing is fetched or
# built from source here (#856).
#
#   docker compose --profile proofs run --build --rm proofs   # the gate
#   sh proofs/refresh.sh                                      # regenerate proofs/Extracted/

FROM ghcr.io/tauten-dev/tauten-lean:v2.1.0@sha256:2787bfe87ec406dad0944bfd58007b49977153b5576bf68c3dc7f89e70e3d6cc AS gate
ENV CI=1

WORKDIR /work/repo
COPY Cargo.toml ./Cargo.toml
COPY crates/gripsack-kernel ./crates/gripsack-kernel
COPY proofs ./proofs
# Reuse the prebuilt mathlib/Aeneas packages from /work/proofs/.lake/packages
# so `lake build` inside the gate runs completely offline.
RUN mkdir -p /work/repo/proofs/.lake/build \
    && ln -s /work/proofs/.lake/packages /work/repo/proofs/.lake/packages

CMD ["cargo-tauten", "proofs"]
