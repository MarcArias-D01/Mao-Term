# Mao-Term shell integration for zsh (loaded via ZDOTDIR).
# Emits OSC 133 (prompt / command marks) and OSC 7 (current directory),
# and defines `mao open <file>` (OSC 7770) to show a file in Mao-Term's viewer.
# See docs/specs/shell-integration.md. Status: tested on Linux (zsh 5.9, powerlevel10k).

# Restore the user's ZDOTDIR and load their config (not when the user's
# ~/.zshrc is what loads us: on a server, `MAO_FROM_RC=1`).
if [[ -z "${MAO_FROM_RC-}" ]]; then
    ZDOTDIR="${MAO_USER_ZDOTDIR:-$HOME}"
    unset MAO_USER_ZDOTDIR
    if [[ -f "$ZDOTDIR/.zshrc" ]]; then
        source "$ZDOTDIR/.zshrc"
    fi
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
        # redraw=1: zle redraws the whole prompt on SIGWINCH, so Mao-Term may
        # erase it before reflowing (docs/specs/prompt-resize.md).
        (( __mao_zle_marks )) && { printf '\e]133;A;redraw=1\a'; __mao_at_prompt=1; }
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

    # zsh/zle is loaded lazily and add-zle-hook-widget gives up without it
    # (configs that bind no keys or widgets, e.g. a plain ~/.zshrc).
    __mao_zle_marks=0
    zmodload zsh/zle 2>/dev/null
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

    # __mao_oni <ascii 0|1> <text>: Maō's art (oni.ans / oni.txt, lines padded
    # to one width) with the text in a speech bubble beside his face.
    __mao_oni() {
        # Declare everything once: a bare `local x` of a set x prints it in zsh.
        local ascii=$1 text=$2 file=$MAO_INTEGRATION_DIR/oni.ans max=40 offset=8
        local row para cur w l side pad bar width=0 i j maxlines
        local -a rows lines words bubble
        if [[ $ascii == 1 ]]; then file=$MAO_INTEGRATION_DIR/oni.txt; offset=7; fi
        if [[ -z "${text//[[:space:]]/}" ]]; then cat -- "$file"; return; fi

        while IFS= read -r row; do rows+=("$row"); done < "$file"
        maxlines=$(( ${#rows} - offset - 2 ))

        # Word wrap; words longer than the bubble are cut.
        for para in "${(@f)text}"; do
            cur=
            words=(${=para})
            for w in $words; do
                while (( ${#w} > max )); do
                    if [[ -n $cur ]]; then lines+=("$cur"); cur=; fi
                    lines+=("${w[1,max]}"); w=${w[max+1,-1]}
                done
                if [[ -z $cur ]]; then cur=$w
                elif (( ${#cur} + 1 + ${#w} <= max )); then cur+=" $w"
                else lines+=("$cur"); cur=$w; fi
            done
            lines+=("$cur")
        done

        local h=─ v=│ tl=╭ tr=╮ bl=╰ br=╯ tail=◀ ell=…
        if [[ $ascii == 1 ]]; then h=-; v='|'; tl=.; tr=.; bl="'"; br="'"; tail='<'; ell=...; fi
        if (( ${#lines} > maxlines )); then
            lines=("${(@)lines[1,maxlines]}")
            lines[maxlines]="${lines[maxlines][1,max-${#ell}]}$ell"
        fi

        for l in "${lines[@]}"; do if (( ${#l} > width )); then width=${#l}; fi; done
        printf -v bar '%*s' $(( width + 2 )) ''
        bar=${bar// /$h}
        bubble=(" $tl$bar$tr")
        for (( i = 1; i <= ${#lines}; i++ )); do
            side=$v
            if (( i == 1 )); then side=$tail; fi
            printf -v pad '%*s' $(( width - ${#lines[i]} )) ''
            bubble+=(" $side ${lines[i]}$pad $v")
        done
        bubble+=(" $bl$bar$br")

        for (( i = 1; i <= ${#rows}; i++ )); do
            j=$(( i - offset ))
            if (( j >= 1 && j <= ${#bubble} )); then
                print -r -- "${rows[i]}${bubble[j]}"
            else
                print -r -- "${rows[i]}"
            fi
        done
    }

    # `mao open <file>`: show a file in Mao-Term's document viewer.
    # `mao oni [--ascii] [message]`: print Maō (half blocks in 24-bit color, or
    # plain ASCII), saying the message in a speech bubble if there is one.
    mao() {
        if [[ "${1-}" == oni ]]; then
            shift
            local ascii=0
            if [[ "${1-}" == --ascii ]]; then ascii=1; shift; fi
            __mao_oni "$ascii" "$*"
            return
        fi
        if [[ "${1-}" != open || -z "${2-}" ]]; then print 'usage: mao open <file> | mao oni [--ascii] [message]'; return 2; fi
        if [[ ! -e "$2" ]]; then print -u2 "mao: no such file: $2"; return 1; fi
        printf '\e]7770;open;file://%s%s\a' "$HOST" "$(__mao_urlencode "${2:A}")"
    }

    precmd_functions=(__mao_precmd $precmd_functions __mao_wrap_prompt)
    preexec_functions+=(__mao_preexec)
fi
