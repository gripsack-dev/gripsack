# Interactive bash: the shared part. Machines add drop-ins under rc.d.
export EDITOR=nvim
eval "$(starship init bash)"
eval "$(zoxide init bash)"
for f in ~/.config/shell/rc.d/*.sh; do [ -r "$f" ] && . "$f"; done
