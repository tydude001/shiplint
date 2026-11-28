#!/bin/bash
# Package a release RPM's files again with the nfpm.yaml and postinst.sh of one commit
# (PLAN § 5.1). Runs inside the container from corpus/Containerfile, with no network:
#   repack.sh <app> <version>
# with /in/base.rpm, /in/nfpm.tar.gz, /in/nfpm.yaml and /in/postinst.sh read-only, and /out
# writable. Nothing from the release is executed.
set -euo pipefail
export LC_ALL=C

app=$1 version=$2
work=$(mktemp -d)
mkdir "$work/stage" "$work/nfpm"
(cd "$work/stage" && rpm2cpio /in/base.rpm | cpio -idm --quiet --no-absolute-filenames)
tar -xzf /in/nfpm.tar.gz -C "$work/nfpm" nfpm

# The edits the apps' packaging/linux/package.sh makes: entries for files a build did not
# stage are dropped, and ${STAGE} becomes the staging directory.
drop=
if [ ! -f "$work/stage/usr/share/zsh/site-functions/_$app-cli" ]; then
    drop='/^  # cli-docs:begin/,/^  # cli-docs:end/d;'
    [ "$app" != soundcraft ] || drop+='\|^  - src: /usr/share/zsh/site-functions/|,/packager: deb/d;'
fi
sed "${drop}s|\${STAGE}|$work/stage|g; s|packaging/linux/postinst.sh|/in/postinst.sh|g" /in/nfpm.yaml >"$work/nfpm.yaml"

maintainer=$(tr '[:lower:]' '[:upper:]' <<<"$app")_MAINTAINER
env VERSION="$version" NFPM_ARCH=amd64 RELEASE=1 "$maintainer=test <test@example.invalid>" \
    "$work/nfpm/nfpm" package -f "$work/nfpm.yaml" -p rpm -t /out/package.rpm >&2
