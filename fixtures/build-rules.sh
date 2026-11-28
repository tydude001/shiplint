#!/bin/bash
# Build the fixtures for the checks in the same pinned debian:bookworm container as build.sh,
# then record their sha256s. Run on the host with no arguments; needs podman and network.
#
#   fixtures/rules/elf/  small ELF files, one per rule, from fixtures/src/rules/
#   fixtures/rules/pkg/  an .rpm and a .deb made from some of them with nfpm
#
# The compiler is not pinned, so a rebuild may differ byte for byte.
set -euo pipefail

IMAGE=docker.io/library/debian@sha256:bcaa875e17c4f1b71b5713e1ae5ae9ae71d1c4613ddd356fce7a6f5c27b6a82e
NFPM_VERSION=2.47.0
NFPM_SHA256=0660ca602b2d2d2ae4781a06c692b3eeb9d437ffea05b831d76e41f4a3188783
EPOCH=1700000000

if [ "${1-}" != --in-container ]; then
    here=$(cd "$(dirname "$0")" && pwd)
    exec podman run --rm --arch amd64 --security-opt label=disable \
        -v "$here:/fixtures" "$IMAGE" bash /fixtures/build-rules.sh --in-container
fi

export DEBIAN_FRONTEND=noninteractive LC_ALL=C
apt-get update -qq
apt-get install -qq -y --no-install-recommends gcc libc6-dev curl ca-certificates >/dev/null
umask 022

work=$(mktemp -d)
cd "$work"
curl -fsSL -o nfpm.tar.gz \
    "https://github.com/goreleaser/nfpm/releases/download/v$NFPM_VERSION/nfpm_${NFPM_VERSION}_Linux_x86_64.tar.gz"
echo "$NFPM_SHA256  nfpm.tar.gz" | sha256sum -c --quiet -
tar -xzf nfpm.tar.gz nfpm

src=/fixtures/src/rules
elf=$work/elf
mkdir "$elf" pkg stub
cc="gcc -Os -s -Wl,-z,max-page-size=4096 -Wl,--build-id=none"

$cc -o "$elf/floor" $src/floor.c -fno-builtin -lm
$cc -shared -fPIC -nostdlib -Wl,-soname,libc.so.6 -Wl,--version-script,$src/stub239.map \
    -o stub/libc.so.6 $src/stub239.c
$cc -shared -fPIC -nostdlib -Wl,--no-as-needed -o "$elf/weak239.so" $src/weak239.c stub/libc.so.6
for name in notes nodlopen shape unversioned loads coverage driver; do
    $cc -o "$elf/$name" $src/$name.c
done
$cc -Wl,--enable-new-dtags,-rpath,/opt/libindynstr.so.9 -o "$elf/sections" $src/sections.c
$cc -shared -fPIC -Wl,-soname,libfixturedep.so.1 -o "$elf/libfixturedep.so.1" $src/dep.c
$cc -o "$elf/needs" $src/needs.c "$elf/libfixturedep.so.1"

find . -exec touch -h -d "@$EPOCH" {} +

content() { # src dst
    printf '  - src: %s\n    dst: "%s"\n' "$1" "$2"
    printf '    file_info:\n      mode: 0755\n      mtime: 2023-11-14T22:13:20Z\n'
}
config() { # name
    cat <<YAML
name: $1
arch: amd64
version: 1.0.0
release: "1"
maintainer: shiplint <fixtures@example.invalid>
description: shiplint test fixture
license: MIT
mtime: 2023-11-14T22:13:20Z
overrides:
  rpm:
    depends:
      - "libc.so.6(GLIBC_2.35)(64bit)"
      - "libX11.so.6()(64bit)"
      - "libXrandr.so.2()(64bit)"
  deb:
    depends:
      - "libc6 (>= 2.34)"
      - libx11-6
contents:
YAML
    content "$elf/floor" /usr/bin/floor
    content "$elf/coverage" /usr/bin/coverage
}

export SOURCE_DATE_EPOCH=$EPOCH
config shiplint-rules >nfpm.yaml
for format in rpm deb; do
    ./nfpm package -f nfpm.yaml -p $format -t "pkg/rules.$format" >/dev/null
done

rm -rf /fixtures/rules
mkdir /fixtures/rules
cp -r "$elf" /fixtures/rules/elf
cp -r pkg /fixtures/rules/pkg
chmod 0644 /fixtures/rules/elf/* /fixtures/rules/pkg/*
cd /fixtures/rules
sha256sum elf/* pkg/* >SHA256SUMS
