#!/bin/sh
set -eu
project="${1:?Buildroot source directory required}"
output="${2:?Buildroot output directory required}"
here="$(CDPATH='' cd -- "$(dirname -- "$0")" && pwd)"
test "$(git -C "$project" rev-parse HEAD)" = 078f99a31528e27b97cc49d51bca9da95a6a036c
make -C "$project" O="$output" qemu_x86_defconfig
sed -i \
  -e '/^BR2_LINUX_KERNEL_CUSTOM_VERSION_VALUE=/d' \
  -e '/^BR2_LINUX_KERNEL_CONFIG_FRAGMENT_FILES=/d' \
  -e '/^BR2_TARGET_ROOTFS_EXT2=/d' \
  -e '/^BR2_SYSTEM_DHCP=/d' \
  -e '/^BR2_x86_pentiumpro=/d' \
  -e '/not set/s/^# BR2_x86_i686 is not set$//' \
  -e '/^BR2_PACKAGE_HOST_QEMU=/d' \
  -e '/^BR2_ROOTFS_POST_IMAGE_SCRIPT=/d' \
  -e '/^BR2_TOOLCHAIN_BUILDROOT=/d' \
  -e '/^BR2_SHARED_LIBS=/d' \
  -e '/^# BR2_TOOLCHAIN_EXTERNAL is not set$/d' \
  -e '/^# BR2_STATIC_LIBS is not set$/d' \
  "$output/.config"
cat >> "$output/.config" <<CONFIG
BR2_LINUX_KERNEL_CUSTOM_VERSION_VALUE="6.6.164"
BR2_LINUX_KERNEL_CONFIG_FRAGMENT_FILES="$here/linux-v86.fragment"
BR2_ROOTFS_POST_BUILD_SCRIPT="$here/install-practice-serial.sh"
BR2_TARGET_ROOTFS_INITRAMFS=y
# BR2_TARGET_ROOTFS_EXT2 is not set
BR2_SYSTEM_DHCP=""
BR2_x86_i686=y
BR2_TOOLCHAIN_EXTERNAL=y
BR2_TOOLCHAIN_EXTERNAL_BOOTLIN=y
BR2_TOOLCHAIN_EXTERNAL_BOOTLIN_X86_I686_MUSL_STABLE=y
BR2_STATIC_LIBS=y
# BR2_PACKAGE_HOST_QEMU is not set
BR2_ROOTFS_POST_IMAGE_SCRIPT=""
CONFIG
make -C "$project" O="$output" olddefconfig
grep -F 'BR2_LINUX_KERNEL_VERSION="6.6.164"' "$output/.config"
grep -x 'BR2_TARGET_ROOTFS_INITRAMFS=y' "$output/.config"

grep -x 'BR2_STATIC_LIBS=y' "$output/.config"
grep -x 'BR2_TOOLCHAIN_EXTERNAL_BOOTLIN_X86_I686_MUSL_STABLE=y' "$output/.config"
