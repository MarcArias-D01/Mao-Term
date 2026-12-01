# Mao-Term shell integration for fish. Loaded with `fish --init-command 'source <this file>'`.
# Emits OSC 133 (prompt / command marks) and OSC 7 (current directory),
# and defines `mao open <file>` (OSC 7770) to show a file in Mao-Term's viewer.
# See docs/specs/shell-integration.md. Status: untested on Linux.

if set -q __mao_term
    return
end
set -g __mao_term 1

function __mao_postexec --on-event fish_postexec
    printf '\e]133;D;%s\a' $status
end

function __mao_preexec --on-event fish_preexec
    printf '\e]133;C\a'
end

function __mao_prompt_start --on-event fish_prompt
    printf '\e]7;file://%s%s\a' (hostname) (string escape --style=url -- $PWD)
    printf '\e]133;A\a'
end

if functions -q fish_prompt
    functions -c fish_prompt __mao_user_prompt
    function fish_prompt
        __mao_user_prompt
        printf '\e]133;B\a'
    end
end

# __mao_oni <ascii 0|1> <text>: Maō's art (oni.ans / oni.txt, lines padded to
# one width) with the text in a speech bubble beside his face.
function __mao_oni --argument-names ascii text
    set -l file $MAO_INTEGRATION_DIR/oni.ans
    set -l offset 8
    if test "$ascii" = 1
        set file $MAO_INTEGRATION_DIR/oni.txt
        set offset 7
    end
    if not string length -q -- (string trim -- "$text")
        cat -- $file
        return
    end

    set -l rows (cat -- $file)
    set -l max 40
    set -l maxlines (math (count $rows) - $offset - 2)

    # Word wrap; words longer than the bubble are cut.
    set -l lines
    for para in (string split \n -- "$text")
        set -l cur ''
        for w in (string split -n ' ' -- $para)
            while test (string length -- "$w") -gt $max
                if test -n "$cur"
                    set -a lines $cur
                    set cur ''
                end
                set -a lines (string sub -l $max -- "$w")
                set w (string sub -s (math $max + 1) -- "$w")
            end
            if test -z "$cur"
                set cur "$w"
            else if test (math (string length -- "$cur") + 1 + (string length -- "$w")) -le $max
                set cur "$cur $w"
            else
                set -a lines $cur
                set cur "$w"
            end
        end
        set -a lines "$cur"
    end

    set -l h ─
    set -l v │
    set -l tl ╭
    set -l tr ╮
    set -l bl ╰
    set -l br ╯
    set -l tail ◀
    set -l ell …
    if test "$ascii" = 1
        set h '-'
        set v '|'
        set tl .
        set tr .
        set bl "'"
        set br "'"
        set tail '<'
        set ell ...
    end
    if test (count $lines) -gt $maxlines
        set lines $lines[1..$maxlines]
        set lines[$maxlines] (string sub -l (math $max - (string length -- $ell)) -- "$lines[$maxlines]")$ell
    end

    set -l width 0
    for l in $lines
        set -l n (string length -- "$l")
        if test $n -gt $width
            set width $n
        end
    end
    set -l bar (string repeat -n (math $width + 2) -- $h)
    set -l bubble " $tl$bar$tr"
    for i in (seq (count $lines))
        set -l side $v
        if test $i -eq 1
            set side $tail
        end
        set -l pad (string repeat -n (math $width - (string length -- "$lines[$i]")) ' ')
        set -a bubble " $side $lines[$i]$pad $v"
    end
    set -a bubble " $bl$bar$br"

    set -l i 0
    for row in $rows
        set i (math $i + 1)
        set -l j (math $i - $offset)
        if test $j -ge 1 -a $j -le (count $bubble)
            printf '%s%s\n' "$row" "$bubble[$j]"
        else
            printf '%s\n' "$row"
        end
    end
end

# `mao open <file>`: show a file in Mao-Term's document viewer.
# `mao oni [--ascii] [message]`: print Maō (half blocks in 24-bit color, or
# plain ASCII), saying the message in a speech bubble if there is one.
function mao
    if test "$argv[1]" = oni
        set -e argv[1]
        set -l ascii 0
        if test "$argv[1]" = --ascii
            set ascii 1
            set -e argv[1]
        end
        __mao_oni $ascii "$argv"
        return
    end
    if test (count $argv) -lt 2; or test "$argv[1]" != open
        echo 'usage: mao open <file> | mao oni [--ascii] [message]'
        return 2
    end
    set -l full (realpath -- $argv[2]); or return 1
    printf '\e]7770;open;file://%s%s\a' (hostname) (string escape --style=url -- $full)
end
