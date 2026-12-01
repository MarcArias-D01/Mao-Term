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
        *)
            echo "unknown request: $verb"
            false
            ;;
    esac
    echo "@@mao-$MAO_NONCE-end $id $?"
done
