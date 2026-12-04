# Prototype for gripsack#492: where should `github:` inference get its facts?

Evidence for https://github.com/gripsack-dev/gripsack/issues/492. Not part of Gripsack; nothing here is built or shipped.

It resolves the 27 release tools of the owner's dotfiles four ways and compares each answer with what the dotfiles pin by hand today (`data/truth.json`, taken from their lock and tool declarations on 2026-12-04):

| Method | Asset equals the hand-written pin |
|---|---|
| aqua registry at `8b4cafd`, read with the `aqua-registry` crate 2026.11.3 | 25 of the 25 it covers; `stropdev/strop` and `HalFrgrd/flyline` are not in the registry |
| The asset rule of #320, literally | 23 of 27 (refuses atuin, eza, fastfetch; picks the musl build of flyline) |
| The same rule with tie-breaks T0 to T2 (`rfc_rule.py`) | 26 of 27 (flyline needs an `asset` line) |
| ubi 0.13.0's asset picker on a glibc host | 13 of 27 |
| ubi's picker with musl forced | 24 of 27 (picks `atuin-server` and `fastfetch-…-polyfilled` without saying so) |

Commands and archive root (`rfc_bins.py`, on the real archives): the #320 rules match the hand-written values for 25 of 27. fastfetch also exposes `flashfetch`, and flyline's shared object counts as an executable unless shared objects are excluded. The registry's `files` match for 24 of 25; it adds the `xhs` alias of `xh`.

Long tail (`sample_fetch.py`, `sample_compare.py`): on 217 random `github_release` packages of the registry (seed 492, latest release), rule and registry agree on 194, the rule refuses 6 and finds nothing for 5 where the registry has an answer, they differ on 7, the registry names an asset the release does not have for 1, and 4 have no Linux x86_64 asset.

## Run it

```sh
git clone https://github.com/aquaproj/aqua-registry vendor/aqua-registry && git -C vendor/aqua-registry checkout 8b4cafd2a18570d38d830ad917fafd56d94e958e
git clone https://github.com/houseabsolute/ubi vendor/ubi && git -C vendor/ubi checkout 88c2ce3   # v0.13.0

python3 fetch.py data --download          # asset lists (already checked in) and the 27 archives, 250 MB
python3 rfc_rule.py data                  # the #320 asset rule, literal and with tie-breaks
(cd aqua-proto && cargo run --release -- ../vendor/aqua-registry/registry.yaml ../data/truth.json > ../data/aqua.json)
(cd ubi-picker && cargo run --release -- ../data > ../data/ubi.json)
python3 rfc_bins.py data                  # archive root and commands: rule and registry against the pins

python3 sample_fetch.py vendor/aqua-registry/registry.yaml data/sample 220
(cd aqua-proto && cargo run --release -- ../vendor/aqua-registry/registry.yaml ../data/sample/truth.json > ../data/sample/aqua.json)
python3 sample_compare.py data/sample
python3 aqua_stats.py vendor/aqua-registry/registry.yaml   # needs PyYAML
```

`ubi-picker` compiles ubi's own `picker.rs`, `arch.rs`, `os.rs` and `extension.rs` unmodified from `vendor/ubi`, because the `ubi` crate keeps `AssetPicker` private. `truth.py` is how `data/truth.json` was made from the dotfiles.
