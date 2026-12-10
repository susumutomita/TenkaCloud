#!/bin/sh
set -eu
target="${1:?Buildroot target directory required}"
test -f "$target/etc/inittab"
mkdir -p "$target/usr/libexec" "$target/mnt"
cat >"$target/usr/libexec/tenka-practice-console" <<'SHELL'
#!/bin/sh
set -eu
if ! grep -q ' /mnt 9p ' /proc/mounts; then
    mount -t 9p -o trans=virtio,version=9p2000.L,rw host9p /mnt
fi
export PS1='~% '
cd /tmp
exec /bin/sh -i
SHELL
chmod 0755 "$target/usr/libexec/tenka-practice-console"
# Replace only generic serial login and any prior generated entry. The guest
# has no externally connected network or user accounts.
sed -i '/# GENERIC_SERIAL$/d; /:\{2\}respawn:\/usr\/libexec\/tenka-practice-console$/d' "$target/etc/inittab"
printf '%s\n' 'ttyS0::respawn:/usr/libexec/tenka-practice-console' >>"$target/etc/inittab"
