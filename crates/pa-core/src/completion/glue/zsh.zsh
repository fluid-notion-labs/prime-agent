# prime-agent completion (zsh). Load with: eval "$(prime-agent complete init zsh)"
zmodload zsh/net/socket 2>/dev/null
_pa_sock="${PRIME_AGENT_CODING_AGENT_DIR:-$HOME/.prime/agent}/complete.sock"

# _pa_query KIND PREFIX: set reply to "label<TAB>detail" rows; ask the resident loop without forking, else run the CLI.
_pa_query() {
    reply=()
    if [[ -S $_pa_sock ]] && zsocket "$_pa_sock" 2>/dev/null; then
        local fd=$REPLY line
        print -u $fd -r -- "$1"$'\t'"$2"$'\t'"$PWD"
        while IFS= read -r -u $fd line; do reply+=("$line"); done
        exec {fd}>&-
        return
    fi
    reply=("${(@f)$(command prime-agent complete "$1" "$2" 2>/dev/null)}")
}

# Plain Tab: argument 1 completes command names, later arguments complete branches and memory ids.
_prime_agent() {
    local kind=label
    (( CURRENT == 2 )) && kind=command
    local -a reply labels
    _pa_query $kind "${words[CURRENT]}"
    labels=("${(@)reply%%$'\t'*}")
    compadd -a labels
}
compdef _prime_agent prime-agent

# Optional Ctrl-Tab. Only reaches zsh if the terminal sends ESC [ 9 ; 5 u for it (kitty/ghostty/alacritty remap).
_pa_ctrl_tab() {
    local -a reply
    _pa_query label "${LBUFFER##*[[:space:]]}"
    [[ -n ${reply[1]} ]] || return
    LBUFFER="${LBUFFER%${LBUFFER##*[[:space:]]}}${reply[1]%%$'\t'*}"
}
zle -N _pa_ctrl_tab
bindkey '^[[9;5u' _pa_ctrl_tab
