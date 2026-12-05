#!/bin/sh
# Stands in for asking the vault: writes the machine's credentials file.
mkdir -p "$HOME/.cache"
printf 'machine pypi.corp.example login me password from-the-vault\n' > "$HOME/.netrc"
chmod 600 "$HOME/.netrc"
echo secrets >> "$HOME/.cache/gripsack-hooks.log"
