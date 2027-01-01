# Security policy

## Supported versions

Only the latest `core-vX.Y.Z` release receives fixes. Gripsack is pre-1.0 and
Linux/WSL x86_64 only.

## Reporting a fault

This is a personal project with one maintainer and user. Report any fault,
including one that breaks a stated guarantee, as an ordinary
[issue](https://github.com/gripsack-dev/gripsack/issues/new/choose).

Include the `grip --version` output, the steps and input that trigger it, and
what you expected. Never paste a real secret into an issue; use an invented
value.

## Scope

In scope:

- the `grip` binary and the Conda helper;
- the reader of `gripsack.toml` and `gripsack.lock`, and the unpacking of
  archives, which take untrusted bytes;
- the store, generations and rollback;
- the release assets and `install.sh`.

What gripsack proves, tests and assumes is listed at
[the wiki](https://github.com/gripsack-dev/gripsack/wiki). A way to break a stated guarantee
is in scope even when it needs a hostile local process.
