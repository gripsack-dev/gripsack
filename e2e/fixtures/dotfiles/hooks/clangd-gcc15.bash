#!/usr/bin/env bash
# Points clangd at the g++ of the `cpp` environment. Harmless to repeat.
mkdir -p "$HOME/.config/clangd" "$HOME/.cache"
printf 'CompileFlags:\n  Compiler: %s\n' "$CPP_GXX" > "$HOME/.config/clangd/config.yaml"
echo clangd-gcc15 >> "$HOME/.cache/gripsack-hooks.log"
