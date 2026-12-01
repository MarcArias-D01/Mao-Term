# Mao-Term shell integration for bash. Loaded with `bash --rcfile <this file>`.
# Emits OSC 133 (prompt / command marks) and OSC 7 (current directory),
# and defines `mao open <file>` (OSC 7770) to show a file in Mao-Term's viewer.
# See docs/specs/shell-integration.md. Status: tested on Linux (bash 5.3).

if [ -n "${__MAO_TERM-}" ]; then return; fi
__MAO_TERM=1

# --rcfile replaces ~/.bashrc, so load the user's config first (not when the
# user's ~/.bashrc is what loads us: on a server, `MAO_FROM_RC=1`).
if [ -z "${MAO_FROM_RC-}" ] && [ -f "$HOME/.bashrc" ]; then . "$HOME/.bashrc"; fi

__mao_urlencode() {
    local LC_ALL=C s="$1" out="" c i
    for ((i = 0; i < ${#s}; i++)); do
        c=${s:i:1}
        case "$c" in
            [a-zA-Z0-9/._~-]) out+="$c" ;;
            *) out+=$(printf '%%%02X' "'$c") ;;
        esac
    done
    printf '%s' "$out"
}

__mao_precmd() {
    local code=$?
    if [ -n "${__mao_ran-}" ]; then printf '\e]133;D;%s\a' "$code"; fi
    __mao_ran=1
    printf '\e]7;file://%s%s\a' "${HOSTNAME-}" "$(__mao_urlencode "$PWD")"
    return $code
}

# Re-wrap PS1 every time: prompt frameworks may rebuild it in PROMPT_COMMAND.
# PS0 (bash >= 4.4) is printed after a command line is read and before it
# runs, which gives the command-start mark (bash has no preexec hook).
__mao_wrap_ps1() {
    case "$PS1" in
        *'133;B'*) ;;
        *) PS1='\[\e]133;A\a\]'"$PS1"'\[\e]133;B\a\]' ;;
    esac
    case "${PS0-}" in
        *'133;C'*) ;;
        *) PS0="${PS0-}"$'\e]133;C\a' ;;
    esac
}

PROMPT_COMMAND="__mao_precmd${PROMPT_COMMAND:+;$PROMPT_COMMAND};__mao_wrap_ps1"

# __mao_oni <ascii 0|1> <text>: Maō's art (oni.ans / oni.txt, lines padded to
# one width) with the text in a speech bubble beside his face.
__mao_oni() {
    local ascii=$1 text=$2 file=$MAO_INTEGRATION_DIR/oni.ans max=40 offset=8
    if [ "$ascii" = 1 ]; then file=$MAO_INTEGRATION_DIR/oni.txt offset=7; fi
    if [ -z "${text//[[:space:]]/}" ]; then cat -- "$file"; return; fi

    local rows=() lines=() words=() bubble=() row para cur w l i j side pad bar width=0
    while IFS= read -r row; do rows+=("$row"); done < "$file"
    local maxlines=$(( ${#rows[@]} - offset - 2 ))

    # Word wrap; words longer than the bubble are cut.
    while IFS= read -r para; do
        cur=
        read -ra words <<< "$para"
        for w in "${words[@]}"; do
            while (( ${#w} > max )); do
                if [ -n "$cur" ]; then lines+=("$cur"); cur=; fi
                lines+=("${w:0:max}"); w=${w:max}
            done
            if [ -z "$cur" ]; then cur=$w
            elif (( ${#cur} + 1 + ${#w} <= max )); then cur+=" $w"
            else lines+=("$cur"); cur=$w; fi
        done
        lines+=("$cur")
    done <<< "$text"

    local h=─ v=│ tl=╭ tr=╮ bl=╰ br=╯ tail=◀ ell=…
    if [ "$ascii" = 1 ]; then h=- v='|' tl=. tr=. bl="'" br="'" tail='<' ell=...; fi
    if (( ${#lines[@]} > maxlines )); then
        lines=("${lines[@]:0:maxlines}")
        l=${lines[maxlines-1]}
        lines[maxlines-1]="${l:0:max-${#ell}}$ell"
    fi

    for l in "${lines[@]}"; do if (( ${#l} > width )); then width=${#l}; fi; done
    printf -v bar '%*s' $(( width + 2 )) ''
    bar=${bar// /$h}
    bubble=(" $tl$bar$tr")
    for i in "${!lines[@]}"; do
        side=$v
        if (( i == 0 )); then side=$tail; fi
        printf -v pad '%*s' $(( width - ${#lines[i]} )) ''
        bubble+=(" $side ${lines[i]}$pad $v")
    done
    bubble+=(" $bl$bar$br")

    for i in "${!rows[@]}"; do
        j=$(( i - offset ))
        if (( j >= 0 && j < ${#bubble[@]} )); then
            printf '%s%s\n' "${rows[i]}" "${bubble[j]}"
        else
            printf '%s\n' "${rows[i]}"
        fi
    done
}

# `mao open <file>`: show a file in Mao-Term's document viewer.
# `mao oni [--ascii] [message]`: print Maō (half blocks in 24-bit color, or
# plain ASCII), saying the message in a speech bubble if there is one.
mao() {
    if [ "${1-}" = oni ]; then
        shift
        local ascii=0
        if [ "${1-}" = --ascii ]; then ascii=1; shift; fi
        __mao_oni "$ascii" "$*"
        return
    fi
    if [ "${1-}" != open ] || [ -z "${2-}" ]; then echo 'usage: mao open <file> | mao oni [--ascii] [message]'; return 2; fi
    if [ ! -e "$2" ]; then echo "mao: no such file: $2" >&2; return 1; fi
    local dir
    dir=$(cd -- "$(dirname -- "$2")" && pwd) || return 1
    printf '\e]7770;open;file://%s%s\a' "${HOSTNAME-}" "$(__mao_urlencode "$dir/$(basename -- "$2")")"
}
