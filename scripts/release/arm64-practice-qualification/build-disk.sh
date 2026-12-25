#!/usr/bin/env bash
# Build the Debian ARM64 guest disk twice from locked packages and require equal
# bytes. This does not publish, upload, or change the repository.
set -euo pipefail
umask 022
export LC_ALL=C TZ=UTC
[[ ${CI:-false} == true && ${RUNNER_OS:-} == Linux && $(uname -m) == aarch64 ]]
[[ $(getconf PAGESIZE) == 4096 ]] # Keep the pinned kernel/image's 4 KiB ABI.
[[ $# == 4 ]] || { echo 'usage: build-disk.sh VERIFIED_BASE.EROFS PINNED_UNKERNEL_DIR DEB_LOCK.JSON NEW_QA_DIR' >&2; exit 2; }
base=$(realpath "$1")
upstream=$(realpath "$2")
lock=$(realpath "$3")
work=$(realpath -m "$4")
here=$(dirname "$(realpath "$0")")
[[ -n ${ZIG:-} && $("$ZIG" version) == 0.16.0 ]] # workflow verifies fixed archive hash first.
[[ $(git -C "$upstream" rev-parse HEAD) == 8c60aa603a3e57e385b2abc7217702faf9a6cf81 ]]
[[ -z $(git -C "$upstream" status --porcelain --untracked-files=no) ]]
[[ $(stat -c %s "$base") == 77791232 ]]
printf '%s  %s\n' 15c80aff5089bf6cbcd82964bcecafa1bea5086aa526170bcbd4974b947cdf78 "$base" | sha256sum -c -
printf '%s  %s\n' 4ced1fba7abe1dd5125883e8c62a372fd1802ad227c1aeb41d18f8a6685bdd2c "$lock" | sha256sum -c -
[[ -n ${RUNNER_TEMP:-} && $work == "$(realpath "$RUNNER_TEMP")/"* && ! -e $work ]]
mkdir -m 0700 "$work"
mkdir "$work/debs" "$work/tools"
# Work on a source copy so the published/browser-proven Unkernel checkout is untouched.
git -C "$upstream" archive HEAD | tar -x -C "$work/tools"
export KW_DISTRO_OUT="$work/images" KW_DISTRO_DIR="$work/tools/guest/distro/debian"
export KW_DISTRO_TRACE=0 KW_DISTRO_HINT=1 KW_DISTRO_FORMATS=erofs
export KW_EROFS_COMPRESS=zstd,level=15 KW_EROFS_OPTS='-C131072 -Efragments'
export SOURCE_DATE_EPOCH=1794781098
# Upstream --first reorders paths but GNU tarfile output drops PAX extended
# attributes. Preserve them for the extracted filesystem above.
python3 - "$work/tools/guest/tools/mktree.py" <<'PY'
from pathlib import Path
import sys
p=Path(sys.argv[1])
old='with tarfile.open(src) as t, tarfile.open(out, "w", format=tarfile.GNU_FORMAT) as o:'
new=old.replace("GNU_FORMAT","PAX_FORMAT")
text=p.read_text()
if text.count(old)!=1:
    raise SystemExit("Unexpected upstream tar reordering code")
p.write_text(text.replace(old,new))
PY
# shellcheck source=/dev/null
. "$work/tools/guest/lib/env.sh"
# shellcheck source=/dev/null
. "$work/tools/guest/lib/image.sh"
ero=$("$guest/tools/erofs-utils.sh")
"$ero/fsck.erofs" "$base"
mkdir "$distro_out"

# The namespace receives only this verified rootfs and minimal synthetic /dev.
cat > "$work/chroot-offline" <<'CHROOT'
#!/usr/bin/env bash
set -euo pipefail
root=$1
shift
mount --make-rprivate /
mount -t tmpfs -o mode=0755,nosuid,noexec,size=2m tmpfs "$root/dev"
mknod -m 666 "$root/dev/null" c 1 3
mknod -m 666 "$root/dev/zero" c 1 5
mknod -m 666 "$root/dev/random" c 1 8
mknod -m 666 "$root/dev/urandom" c 1 9
mount -t tmpfs -o mode=0755,nosuid,nodev,noexec,size=16m tmpfs "$root/run"
mkdir -m 1777 "$root/run/lock"
mount -t proc -o nosuid,nodev,noexec proc "$root/proc"
exec /usr/sbin/chroot "$root" /usr/bin/env -i HOME=/root LC_ALL=C TZ=UTC \
     PATH=/usr/sbin:/usr/bin:/sbin:/bin SOURCE_DATE_EPOCH=1794781098 \
     DEBIAN_FRONTEND=noninteractive "$@"
CHROOT

in_guest() {
  local root=$1
  shift
  sudo -n unshare --mount --pid --net --fork --kill-child \
    /bin/bash "$work/chroot-offline" "$root" "$@"
}

verify_inventory() {
  in_guest "$1" /usr/bin/dpkg-query -W \
    -f='${db:Status-Abbrev}\t${binary:Package}\t${Version}\t${Architecture}\t${source:Package}\t${source:Version}\n'
}

apt=(
  /usr/bin/apt-get -q -y --no-install-recommends --no-remove
  -o APT::Color=0 -o Dpkg::Use-Pty=0 -o Acquire::Retries=0
  -o Dir::Cache::pkgcache= -o Dir::Cache::srcpkgcache=
  -o Dir::Log::Terminal=/run/qa-apt-terminal.log
  -o Dir::Log::History=/run/qa-apt-history.log
  -o Dpkg::Options::=--log=/run/qa-dpkg.log
  -o 'Dpkg::Options::=--path-include=/usr/share/doc/*'
  -o Dir::Cache::Archives=/qa-debs/
)

build_once() {
  local n=$1 stage="$work/root-$1" tar="$work/tree-$1.tar" id uuid mzblocks tar_sha out audit
  mkdir "$stage"
  sudo -n "$ero/fsck.erofs" --extract="$stage" --preserve --xattrs "$base"
  # Neither the posted image nor apt packages are allowed to provide these staging paths.
  [[ ! -e "$stage/qa-debs" && ! -L "$stage/qa-debs" && ! -e "$stage/usr/sbin/policy-rc.d" && ! -L "$stage/usr/sbin/policy-rc.d" ]]
  sudo -n install -d -m 0755 "$stage/qa-debs"
  verify_inventory "$stage" > "$work/before-$n.tsv"
  in_guest "$stage" "${apt[@]}" --print-uris install awscli=2.23.6-1 > "$work/apt-$n.txt"
  python3 "$here/verified-debs.py" "$lock" plan "$work/before-$n.tsv" "$work/apt-$n.txt" "$work/debs" "$work/archive-$n.tsv"
  while IFS=$'\t' read -r file name; do
    sudo -n install -m 0644 "$file" "$stage/qa-debs/$name"
  done < "$work/archive-$n.tsv"
  printf '#!/bin/sh\nexit 101\n' | sudo -n tee "$stage/usr/sbin/policy-rc.d" >/dev/null
  sudo -n chmod 0755 "$stage/usr/sbin/policy-rc.d"
  in_guest "$stage" "${apt[@]}" --no-download install awscli=2.23.6-1
  audit=$(in_guest "$stage" /usr/bin/dpkg --audit)
  [[ -z $audit ]]
  verify_inventory "$stage" > "$work/after-$n.tsv"
  python3 "$here/verified-debs.py" "$lock" compare "$work/before-$n.tsv" "$work/after-$n.tsv"
  # The executable itself, ABI and system Python, not an application shell shim.
  in_guest "$stage" /usr/bin/dpkg-query -S /usr/bin/aws | grep -Fx 'awscli: /usr/bin/aws'
  in_guest "$stage" /usr/bin/aws --version | grep -E '^aws-cli/2\.23\.6 Python/3\.13\.'
  sudo -n test -r "$stage/usr/share/doc/awscli/copyright"
  sudo -n rm "$stage/usr/sbin/policy-rc.d"
  sudo -n rm -r -- "$stage/qa-debs"

  # No byte-affecting wall clock or local uid. Preserve low-level filesystem
  # attributes; omit only generated package-manager logs and inode-specific cache.
  sudo -n tar --format=pax --pax-option='exthdr.name=%d/PaxHeaders/%f,delete=atime,delete=ctime' \
    --numeric-owner --one-file-system --sort=name --acls --xattrs --xattrs-include='*' \
    --mtime="@$SOURCE_DATE_EPOCH" --clamp-mtime \
    --exclude='./var/log/alternatives.log' --exclude='./var/cache/ldconfig/aux-cache' \
    -C "$stage" -cf - . > "$tar"
  tar_sha=$(sha256sum "$tar" | cut -d' ' -f1)
  printf 'QA build %s input filesystem tar sha256=%s\n' "$n" "$tar_sha"
  id="debian-13.7-awscli-2.23.6-1-${tar_sha:0:16}"
  uuid=$(printf '%s' "$id" | sha256sum | sed -E 's/^(.{8})(.{4}).(.{3}).(.{3})(.{12}).*/\1-\2-4\3-8\4-\5/')
  # Recompute KWDISTRO prefetch/background hints from NEW compressed extent offsets.
  distro_erofs "qa-$n" "$tar" "$uuid" "$SOURCE_DATE_EPOCH" "$ero"
  out="$distro_out/qa-$n.erofs.tmp"
  distro_hint "$out" debian "$id" "$ero" "$distro_out/qa-$n.boot" "$mzblocks" "$distro_out/qa-$n.warm"
  "$ero/fsck.erofs" --extract "$out" >/dev/null # check every compressed inode, no write path
  mv "$out" "$work/debian-awscli-$n.erofs"
}

build_once 1
build_once 2
cmp "$work/debian-awscli-1.erofs" "$work/debian-awscli-2.erofs"
mv "$work/debian-awscli-1.erofs" "$work/debian-awscli.erofs"
sha=$(sha256sum "$work/debian-awscli.erofs" | cut -d' ' -f1)
bytes=$(stat -c %s "$work/debian-awscli.erofs")
[[ $bytes -gt 77791232 && $bytes -le $((160 * 1024 * 1024)) ]]
printf '{"kind":"qa-only-debian-awscli-arm64","sha256":"%s","bytes":%s,"twoIndependentBuildsMatch":true}\n' "$sha" "$bytes" > "$work/qa-disk.json"
cat "$work/qa-disk.json"
