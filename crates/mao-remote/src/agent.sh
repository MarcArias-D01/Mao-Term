# Mao-Term's panel data channel (docs/decisions/0009-remote-data-channel.md).
# Read on the server by `sh -s`, after a `MAO_NONCE=<random>` line: answers one
# request per line on stdin,
#   <id> <verb> [argument]
# with a framed reply on stdout (the nonce keeps file names and contents from
# ever looking like a frame marker):
#   @@mao-<nonce>-begin <id>
#   ...body...
#   @@mao-<nonce>-end <id> <exit status>
# POSIX sh only (dash, busybox ash); nothing is installed or written.
export LC_ALL=C
echo "@@mao-$MAO_NONCE-ready"
while IFS= read -r line; do
    id=${line%% *}
    rest=${line#"$id"}
    rest=${rest# }
    verb=${rest%% *}
    arg=${rest#"$verb"}
    arg=${arg# }
    echo "@@mao-$MAO_NONCE-begin $id"
    case $verb in
        home)
            printf '%s\n' "$HOME"
            ;;
        ls)
            # One entry per line; directories (also through symlinks) end in /.
            # A broken symlink inside is not the folder failing: only an
            # unreadable folder is.
            if [ -d "$arg" ] && [ -r "$arg" ] && [ -x "$arg" ]; then
                ls -1ApL -- "$arg" 2>/dev/null
                true
            else
                echo "cannot open $arg"
                false
            fi
            ;;
        cat)
            # cat <max bytes> <path>: base64, so any bytes survive the framing.
            max=${arg%% *}
            path=${arg#"$max"}
            path=${path# }
            head -c "$max" -- "$path" | base64
            ;;
        tail)
            # tail <offset> <max bytes> <path>: the size, then what follows
            # byte <offset> (at most <max>), base64. The viewer follows logs.
            off=${arg%% *}
            rest=${arg#"$off"}
            rest=${rest# }
            max=${rest%% *}
            path=${rest#"$max"}
            path=${path# }
            if [ -f "$path" ] && [ -r "$path" ]; then
                size=$(wc -c < "$path")
                size=$((size + 0))
                echo "$size"
                if [ "$size" -gt "$off" ] && [ "$max" -gt 0 ]; then
                    tail -c +$((off + 1)) -- "$path" | head -c "$max" | base64
                fi
                true
            else
                echo "cannot read $path"
                false
            fi
            ;;
        sys)
            echo "##stat"; cat /proc/stat 2>/dev/null
            echo "##meminfo"; cat /proc/meminfo 2>/dev/null
            echo "##uptime"; cat /proc/uptime 2>/dev/null
            echo "##netdev"; cat /proc/net/dev 2>/dev/null
            echo "##df"; df -Pk 2>/dev/null
            echo "##os"; grep '^PRETTY_NAME=' /etc/os-release 2>/dev/null || uname -sr
            echo "##host"; cat /proc/sys/kernel/hostname 2>/dev/null || hostname
            ;;
        ps)
            echo "##ncpu"
            getconf _NPROCESSORS_ONLN 2>/dev/null || grep -c '^processor' /proc/cpuinfo
            echo "##ps"
            ps -eo pid=,ppid=,pcpu=,rss=,etimes=,comm=,args= 2>/dev/null
            echo "##cwd"
            # Other users' folders can't be read: that is not a failure.
            ls -l /proc/[0-9]*/cwd 2>/dev/null || true
            ;;
        shell)
            basename -- "${SHELL:-sh}"
            ;;
        install)
            # install <rc, relative to $HOME> <base64 line> <name>=<base64>...
            # Copies the files to ~/.config/mao-term and adds a marked block
            # with the line to the rc file (once), keeping a copy of the
            # original rc for an exact uninstall.
            set -f
            # shellcheck disable=SC2086
            set -- $arg
            set +f
            rc="$HOME/$1"
            line=$(printf '%s' "$2" | base64 -d)
            shift 2
            dir="$HOME/.config/mao-term"
            mkdir -p "$dir" && chmod 700 "$dir"
            status=0
            for f in "$@"; do
                printf '%s' "${f#*=}" | base64 -d > "$dir/${f%%=*}" || status=1
            done
            if [ $status -ne 0 ]; then
                echo "cannot write $dir"
                false
            elif grep -q '^# >>> mao-term integration >>>$' "$rc" 2>/dev/null; then
                echo "already in $rc"
            else
                mkdir -p "$(dirname -- "$rc")"
                if [ -f "$rc" ]; then
                    cp -p -- "$rc" "$dir/rc.orig"
                else
                    : > "$dir/rc.none"
                fi
                {
                    # The block starts on a line of its own.
                    if [ -s "$rc" ] && [ -n "$(tail -c 1 -- "$rc")" ]; then echo; fi
                    echo '# >>> mao-term integration >>>'
                    printf '%s\n' "$line"
                    echo '# <<< mao-term integration <<<'
                } >> "$rc"
                echo "added to $rc"
            fi
            ;;
        uninstall)
            # uninstall <rc, relative to $HOME>: the rc file back as it was
            # (exactly, if untouched since), and ~/.config/mao-term removed.
            rc="$HOME/$arg"
            dir="$HOME/.config/mao-term"
            if [ -f "$rc" ]; then
                tmp="$rc.mao-tmp.$$"
                sed '/^# >>> mao-term integration >>>$/,/^# <<< mao-term integration <<<$/d' "$rc" > "$tmp"
                if [ -f "$dir/rc.orig" ] && cmp -s "$tmp" "$dir/rc.orig"; then
                    cat "$dir/rc.orig" > "$rc"
                elif [ -f "$dir/rc.orig" ] && { cat "$dir/rc.orig"; echo; } | cmp -s "$tmp" -; then
                    # The newline added before the block goes too.
                    cat "$dir/rc.orig" > "$rc"
                elif [ -f "$dir/rc.none" ] && [ ! -s "$tmp" ]; then
                    rm -f -- "$rc"
                else
                    # Changed since: only our block is taken out.
                    cat "$tmp" > "$rc"
                fi
                rm -f -- "$tmp"
            fi
            rm -rf -- "$dir"
            echo "removed from $rc"
            ;;
        *)
            echo "unknown request: $verb"
            false
            ;;
    esac
    echo "@@mao-$MAO_NONCE-end $id $?"
done
