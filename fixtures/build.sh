#!/bin/bash
# Build the fixture ELFs and packages in a pinned debian:bookworm container, then record their
# sha256s. Run on the host with no arguments; needs podman and network access.
#
#   fixtures/elf/  small ELF files, from fixtures/src/
#   fixtures/pkg/  .rpm and .deb files made with nfpm, and AppImages
#
# nfpm does not build AppImages. A type 2 AppImage is an ELF runtime with a squashfs image
# appended, so each one here is assembled directly: a stub ELF marked `AI\x02` at byte 8, then
# mksquashfs output. The stub only returns; no fixture is ever run.
#
# The distro packages (gcc, squashfs-tools) are not pinned, so a rebuild may differ byte for
# byte. After a rebuild, review the golden JSON changes before committing them.
set -euo pipefail

IMAGE=docker.io/library/debian@sha256:bcaa875e17c4f1b71b5713e1ae5ae9ae71d1c4613ddd356fce7a6f5c27b6a82e
NFPM_VERSION=2.47.0
NFPM_SHA256=0660ca602b2d2d2ae4781a06c692b3eeb9d437ffea05b831d76e41f4a3188783
EPOCH=1700000000

if [ "${1-}" != --in-container ]; then
    here=$(cd "$(dirname "$0")" && pwd)
    exec podman run --rm --arch amd64 --security-opt label=disable \
        -v "$here:/fixtures" "$IMAGE" bash /fixtures/build.sh --in-container
fi

export DEBIAN_FRONTEND=noninteractive LC_ALL=C
apt-get update -qq
apt-get install -qq -y --no-install-recommends gcc libc6-dev squashfs-tools curl ca-certificates >/dev/null
umask 022

work=$(mktemp -d)
cd "$work"
curl -fsSL -o nfpm.tar.gz \
    "https://github.com/goreleaser/nfpm/releases/download/v$NFPM_VERSION/nfpm_${NFPM_VERSION}_Linux_x86_64.tar.gz"
echo "$NFPM_SHA256  nfpm.tar.gz" | sha256sum -c --quiet -
tar -xzf nfpm.tar.gz nfpm

src=/fixtures/src
elf=$work/elf
mkdir "$elf" pkg
cc="gcc -Os -s -Wl,-z,max-page-size=4096 -Wl,--build-id=none"
$cc -shared -fPIC -Wl,-soname,libfixture.so.1 -o "$elf/libfixture.so.1" $src/libfixture.c
$cc -o "$elf/fixture" $src/fixture.c "$elf/libfixture.so.1"
$cc -o "$elf/runtime" $src/runtime.c
printf 'AI\002' | dd of="$elf/runtime" bs=1 seek=8 conv=notrunc status=none

printf 'A shiplint test fixture.\n' >README
printf 'A name with a space and a non-ASCII letter.\n' >notes
find . -exec touch -h -d "@$EPOCH" {} +

content() { # src dst mode [type]
    printf '  - src: %s\n    dst: "%s"\n' "$1" "$2"
    [ -z "${4-}" ] || printf '    type: %s\n' "$4"
    printf '    file_info:\n      mode: %s\n      mtime: 2023-11-14T22:13:20Z\n' "$3"
}
header() { # name
    cat <<YAML
name: $1
arch: amd64
version: 1.0.0
release: "1"
maintainer: shiplint <fixtures@example.invalid>
description: shiplint test fixture
license: MIT
mtime: 2023-11-14T22:13:20Z
YAML
}
main_config() { # compression
    header shiplint-fixture
    cat <<'YAML'
recommends: [libfixture-recommended]
suggests: [libfixture-suggested]
provides: ["fixture-virtual = 1.0"]
conflicts: [fixture-rival]
replaces: [fixture-old]
overrides:
  rpm:
    depends:
      - "glibc >= 2.36"
      - "libc.so.6(GLIBC_2.34)(64bit)"
      - "(vulkan-loader or libglvnd-egl)"
      - alsa-lib
  deb:
    depends:
      - "libc6 (>= 2.36)"
      - "libvulkan1 | libegl1"
      - libasound2
    recommends: [libfixture-recommended, "libfixture-other (<< 2)"]
    suggests: [libfixture-suggested]
    provides: ["fixture-virtual (= 1.0)"]
    conflicts: [fixture-rival]
    replaces: [fixture-old]
deb:
  predepends: [fixture-pre]
  breaks: ["fixture-broken (<< 1.0)"]
YAML
    printf '  compression: %s\nrpm:\n  compression: %s\n' "$1" "$1"
    echo contents:
    content "$elf/fixture" /usr/bin/fixture 0755
    content "$elf/libfixture.so.1" /usr/lib/fixture/libfixture.so.1 0644
    content "$elf/fixture" /usr/lib/fixture/helper 04755
    content libfixture.so.1 /usr/lib/fixture/libfixture.so 0777 symlink
    content $src/fixture.desktop /usr/share/applications/fixture.desktop 0644
    content README /usr/share/doc/fixture/README 0644
    content notes "/usr/share/doc/fixture/read mé.txt" 0600
    printf '  - dst: /var/lib/fixture\n    type: dir\n    file_info:\n      mode: 0750\n'
}
mime_config() {
    header shiplint-fixture-mime
    echo contents:
    for dir in /usr/share/mime /usr/share/mime/packages; do
        printf '  - dst: %s\n    type: dir\n    file_info:\n      mode: 0755\n' "$dir"
    done
    content $src/fixture.xml /usr/share/mime/packages/fixture.xml 0644
}

export SOURCE_DATE_EPOCH=$EPOCH
for compression in gzip xz zstd; do
    suffix=-$compression
    [ $compression != gzip ] || suffix=
    main_config $compression >nfpm.yaml
    for format in rpm deb; do
        ./nfpm package -f nfpm.yaml -p $format -t "pkg/fixture$suffix.$format" >/dev/null
    done
done
mime_config >nfpm.yaml
./nfpm package -f nfpm.yaml -p rpm -t pkg/fixture-mime.rpm >/dev/null
unset SOURCE_DATE_EPOCH

app=$work/AppDir
mkdir -p "$app/usr/bin" "$app/usr/lib/fixture" "$app/usr/share/applications" "$app/usr/share/doc/fixture"
install -m 0755 "$elf/fixture" "$app/usr/bin/fixture"
ln "$app/usr/bin/fixture" "$app/usr/bin/fixture-hardlink"
install -m 4755 "$elf/fixture" "$app/usr/lib/fixture/helper"
install -m 0644 "$elf/libfixture.so.1" "$app/usr/lib/fixture/libfixture.so.1"
ln -s libfixture.so.1 "$app/usr/lib/fixture/libfixture.so"
install -m 0644 $src/fixture.desktop "$app/usr/share/applications/fixture.desktop"
install -m 0600 notes "$app/usr/share/doc/fixture/read mé.txt"
: >"$app/usr/share/doc/fixture/empty"
# Larger than one 128 KiB block, with a hole, so more than one block and a fragment are read.
{ printf '\177ELF'; yes shiplint 2>/dev/null | head -c 300000 || true; head -c 300000 /dev/zero; printf 'tail'; } >"$app/usr/lib/fixture/blocks"
ln -s usr/bin/fixture "$app/AppRun"
ln -s usr/share/applications/fixture.desktop "$app/fixture.desktop"
for compression in gzip xz zstd; do
    suffix=-$compression
    [ $compression != zstd ] || suffix=
    mksquashfs "$app" fs.squashfs -comp $compression -root-owned -noappend -no-xattrs \
        -mkfs-time $EPOCH -all-time $EPOCH -quiet -no-progress >/dev/null
    cat "$elf/runtime" fs.squashfs >"pkg/fixture$suffix.AppImage"
    rm fs.squashfs
done

rm -rf /fixtures/elf /fixtures/pkg
cp -r "$elf" /fixtures/elf
cp -r pkg /fixtures/pkg
chmod 0644 /fixtures/pkg/* /fixtures/elf/*
cd /fixtures
sha256sum elf/* pkg/* >SHA256SUMS
