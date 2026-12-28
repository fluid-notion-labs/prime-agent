# prime-agent completion (bash). Load with: eval "$(prime-agent complete init bash)"
_pa_sock="${PRIME_AGENT_CODING_AGENT_DIR:-$HOME/.prime/agent}/complete.sock"

# _pa_query KIND PREFIX: print "label<TAB>detail" rows; ask the resident loop, else run the CLI.
_pa_query() {
    if [ -S "$_pa_sock" ]; then
        if command -v socat >/dev/null 2>&1; then
            printf '%s\t%s\t%s\n' "$1" "$2" "$PWD" | socat - "UNIX-CONNECT:$_pa_sock" 2>/dev/null && return
        elif command -v ncat >/dev/null 2>&1; then
            printf '%s\t%s\t%s\n' "$1" "$2" "$PWD" | ncat -U "$_pa_sock" 2>/dev/null && return
        fi
    fi
    command prime-agent complete "$1" "$2" 2>/dev/null
}

# Plain Tab: argument 1 completes command names, later arguments complete branches and memory ids.
_pa_tab() {
    local kind=label rows
    [ "$COMP_CWORD" -eq 1 ] && kind=command
    rows=$(_pa_query "$kind" "${COMP_WORDS[COMP_CWORD]}") || return 0
    mapfile -t COMPREPLY < <(printf '%s\n' "$rows" | cut -f1)
}
complete -F _pa_tab prime-agent

# Optional Ctrl-Tab. Only reaches bash if the terminal sends ESC [ 9 ; 5 u for it (kitty/ghostty/alacritty remap).
_pa_ctrl_tab() {
    local head=${READLINE_LINE:0:READLINE_POINT} tail=${READLINE_LINE:READLINE_POINT} word rows first
    word=${head##*[[:space:]]}
    rows=$(_pa_query label "$word") || return 0
    first=$(printf '%s\n' "$rows" | head -n1 | cut -f1)
    [ -n "$first" ] || return 0
    READLINE_LINE="${head%"$word"}$first$tail"
    READLINE_POINT=$((${#head} - ${#word} + ${#first}))
}
bind -x '"\e[9;5u": _pa_ctrl_tab'
