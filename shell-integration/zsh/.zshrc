# Mao-Term shell integration for zsh (loaded via ZDOTDIR).
# Emits OSC 133 (prompt / command marks) and OSC 7 (current directory),
# and defines `mao open <file>` (OSC 7770) to show a file in Mao-Term's viewer.
# See docs/specs/shell-integration.md. Status: tested on Linux (zsh 5.9, powerlevel10k).

# Restore the user's ZDOTDIR and load their config.
ZDOTDIR="${MAO_USER_ZDOTDIR:-$HOME}"
unset MAO_USER_ZDOTDIR
if [[ -f "$ZDOTDIR/.zshrc" ]]; then
    source "$ZDOTDIR/.zshrc"
fi

if [[ -z "${__MAO_TERM-}" ]]; then
    __MAO_TERM=1

    __mao_urlencode() {
        local LC_ALL=C s="$1" out="" c i
        for (( i = 1; i <= ${#s}; i++ )); do
            c="${s[i]}"
            case "$c" in
                [a-zA-Z0-9/._~-]) out+="$c" ;;
                *) out+=$(printf '%%%02X' "'$c") ;;
            esac
        done
        print -rn -- "$out"
    }

    __mao_precmd() {
        local code=$?
        [[ -n "${__mao_ran-}" ]] && printf '\e]133;D;%s\a' "$code"
        __mao_ran=1
        printf '\e]7;file://%s%s\a' "$HOST" "$(__mao_urlencode "$PWD")"
        (( __mao_zle_marks )) && { printf '\e]133;A\a'; __mao_at_prompt=1; }
    }

    __mao_preexec() {
        __mao_at_prompt=0
        printf '\e]133;C\a'
    }

    # Prompt marks. Themes such as powerlevel10k rebuild PROMPT in a precmd
    # hook they force to run last, so marks put inside PS1 get lost. Instead,
    # A is emitted in precmd (right before the prompt is drawn) and B when the
    # line editor starts. The flag keeps `read -e`/`vared` inside a running
    # command from faking a prompt.
    __mao_line_init() {
        (( __mao_at_prompt )) || return 0
        __mao_at_prompt=0
        printf '\e]133;B\a'
    }

    __mao_zle_marks=0
    if autoload -Uz add-zle-hook-widget 2>/dev/null \
        && add-zle-hook-widget zle-line-init __mao_line_init 2>/dev/null; then
        __mao_zle_marks=1
    fi

    # Fallback for zsh < 5.3: wrap PS1, re-wrapping each time since themes may
    # rebuild it in precmd.
    __mao_wrap_prompt() {
        (( __mao_zle_marks )) && return 0
        [[ "$PS1" == *'133;B'* ]] || PS1=$'%{\e]133;A\a%}'"$PS1"$'%{\e]133;B\a%}'
    }

    # `mao open <file>`: show a file in Mao-Term's document viewer.
    mao() {
        if [[ "${1-}" != open || -z "${2-}" ]]; then print 'usage: mao open <file>'; return 2; fi
        if [[ ! -e "$2" ]]; then print -u2 "mao: no such file: $2"; return 1; fi
        printf '\e]7770;open;file://%s%s\a' "$HOST" "$(__mao_urlencode "${2:A}")"
    }

    precmd_functions=(__mao_precmd $precmd_functions __mao_wrap_prompt)
    preexec_functions+=(__mao_preexec)
fi
