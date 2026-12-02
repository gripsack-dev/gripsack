import {
  defineWorkspace, file, hook, lit, literalText, profile, sh, symlinkTo, workspace,
} from "@gripsack/core";

// sh`...` runs on the host /bin/sh with -e -u (POSIX sh has no pipefail).
// Use it for hooks that drive host tools living outside the store.
const register = hook("register-editor", {
  trigger: "post_link",
  run: sh`
    state="$HOME/.local/state/editor"
    mkdir -p "$state"
    # Optional host tool: skip it explicitly instead of failing the hook.
    if command -v editor-cli >/dev/null 2>&1; then
      editor-cli theme set "$THEME"
    fi
    printf '%s\n' "$THEME" > "$state/registered"
  `.env("THEME", lit("dark")).build(),
});

const dotfiles = profile("dotfiles", {
  files: [file({
    content: literalText('theme = "dark"\n'),
    destination: symlinkTo("~/.config/editor/config.toml"),
  })],
  hooks: ["register-editor"],
});

export default defineWorkspace(() => workspace({ outputs: [register, dotfiles] }));
