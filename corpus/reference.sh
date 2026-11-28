#!/bin/bash
# Print an artifact's arch, declared relations, file list and ELF files, using only the distro's
# own tools. It is the independent answer that `shiplint inspect` is compared with, so it must
# never be derived from shiplint's code or output.
#
# Runs inside the container from corpus/Containerfile, with the artifact mounted read-only:
#   reference.sh /in/<artifact>
# Output is tab-separated: meta, relation, file and elf records.
set -euo pipefail
export LC_ALL=C

in=$1
work=$(mktemp -d)
mkdir "$work/root" "$work/control"

# Turn `ls -l` style lines (from `tar -tv` and `unsquashfs -lln`) into file records.
# $1 is the prefix every name carries.
listing() {
    awk -v prefix="$1" '
    function bit(s, i, v) { c = substr(s, i, 1); return (c != "-" && c != "S" && c != "T") ? v : 0 }
    function octal(s,    m, sp) {
        m = bit(s,2,256) + bit(s,3,128) + bit(s,4,64) + bit(s,5,32) + bit(s,6,16) + bit(s,7,8) \
          + bit(s,8,4) + bit(s,9,2) + bit(s,10,1)
        sp = 0
        if (substr(s,4,1) ~ /[sS]/) sp += 2048
        if (substr(s,7,1) ~ /[sS]/) sp += 1024
        if (substr(s,10,1) ~ /[tT]/) sp += 512
        return sprintf("%04o", m + sp)
    }
    match($0, /^[^ ]+ +[^ ]+ +[0-9,]+ +[0-9-]+ +[0-9:]+ /) {
        name = substr($0, RLENGTH + 1)
        split($0, f, / +/)
        perms = f[1]; size = f[3]; type = substr(perms, 1, 1); target = "-"; link = ""
        if (type == "l") { at = index(name, " -> "); target = substr(name, at + 4); name = substr(name, 1, at - 1) }
        if (type == "h") { at = index(name, " link to "); link = substr(name, at + 9); name = substr(name, 1, at - 1) }
        if (index(name, prefix) != 1) next
        name = substr(name, length(prefix) + 1)
        sub(/\/$/, "", name); sub(/^\//, "", name)
        if (name == "" || name == ".") next
        name = "/" name
        if (type == "h") { sub(/^\.?\/?/, "/", link); size = sizes[link]; type = "-" }
        kind = type == "-" ? "file" : type == "d" ? "dir" : type == "l" ? "symlink" : \
               type == "c" ? "char" : type == "b" ? "block" : type == "p" ? "fifo" : "socket"
        if (kind == "file") sizes[name] = size; else size = "-"
        printf "file\t%s\t%s\t%s\t%s\t%s\n", name, kind, octal(perms), size, target
    }'
}

untar() { # member-name, archive on stdin, tar arguments after
    local name=$1; shift
    case $name in
        *.gz) tar -z "$@" ;;
        *.xz) tar -J "$@" ;;
        *.zst) tar --zstd "$@" ;;
        *) tar "$@" ;;
    esac
}

elf_records() {
    find "$work/root" -type f -print0 | while IFS= read -r -d '' f; do
        if [ "$(head -c4 "$f" | od -An -tx1 | tr -d ' \n')" = 7f454c46 ]; then
            printf 'elf\t%s\t%s\t%s\n' "${f#"$work/root"}" "$(stat -c %s "$f")" "$(sha256sum "$f" | cut -d' ' -f1)"
        fi
    done | sort
}

case $(head -c4 "$in" | od -An -tx1 | tr -d ' \n') in
edabeedb) # rpm
    q() { rpm -qp --nosignature --nodigest "$@" "$in"; }
    printf 'meta\tarch\t%s\n' "$(q --qf '%{ARCH}')"
    for kind in requires recommends suggests supplements enhances provides conflicts obsoletes; do
        q --"$kind" | sed "s/^/relation\t$kind\t/"
    done
    q --qf '[%{FILEMODES:octal}\t%{FILESIZES}\t%{FILENAMES}\t%{FILELINKTOS}\n]' |
        awk -F'\t' 'NF == 4 {
            mode = sprintf("%06d", $1); type = substr(mode, 1, 2)
            kind = type == "10" ? "file" : type == "04" ? "dir" : type == "12" ? "symlink" : \
                   type == "02" ? "char" : type == "06" ? "block" : type == "01" ? "fifo" : "socket"
            printf "file\t%s\t%s\t%s\t%s\t%s\n", $3, kind, substr(mode, 3), \
                kind == "file" ? $2 : "-", kind == "symlink" ? $4 : "-"
        }' | sort
    (cd "$work/root" && rpm2cpio "$in" | cpio -idm --quiet --no-absolute-filenames)
    ;;
213c6172) # ar: deb
    control=$(ar t "$in" | grep '^control\.tar')
    data=$(ar t "$in" | grep '^data\.tar')
    ar p "$in" "$control" | untar "$control" -x -C "$work/control"
    fields=$(awk '/^[ \t]/ { sub(/^[ \t]+/, ""); line = line " " $0; next }
                  { if (line != "") print line; line = $0 }
                  END { if (line != "") print line }' "$work/control/control")
    field() { sed -n "s/^$1:[ \t]*//Ip" <<<"$fields"; }
    printf 'meta\tarch\t%s\n' "$(field Architecture)"
    for pair in requires:Depends pre_depends:Pre-Depends recommends:Recommends suggests:Suggests \
        enhances:Enhances provides:Provides conflicts:Conflicts breaks:Breaks replaces:Replaces; do
        field "${pair#*:}" | tr ',' '\n' | sed 's/^[ \t]*//; s/[ \t]*$//' |
            sed -n "/./s/^/relation\t${pair%:*}\t/p"
    done
    ar p "$in" "$data" | untar "$data" -tv --numeric-owner --quoting-style=literal | listing . | sort
    ar p "$in" "$data" | untar "$data" -x -C "$work/root"
    ;;
7f454c46) # AppImage
    header() { readelf -h "$in" 2>/dev/null | sed -n "s/^ *$1: *//p" | awk '{ print $1 }'; }
    offset=$(($(header 'Start of section headers') + $(header 'Size of section headers') * $(header 'Number of section headers')))
    case $(readelf -h "$in" 2>/dev/null | sed -n 's/^ *Machine: *//p') in
        *X86-64*) arch=x86_64 ;;
        *AArch64*) arch=aarch64 ;;
        *RISC-V*) arch=riscv64 ;;
        *) arch=unknown ;;
    esac
    printf 'meta\tarch\t%s\n' "$arch"
    unsquashfs -o "$offset" -lln "$in" | listing squashfs-root | sort
    unsquashfs -o "$offset" -no-xattrs -q -n -f -d "$work/root" "$in" >&2
    ;;
*)
    echo "reference.sh: unknown format: $in" >&2
    exit 2
    ;;
esac
elf_records
