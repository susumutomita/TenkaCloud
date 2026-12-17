# Explicit Ubuntu 22.04 ARM64 source-measurement lane

Use this only for the exact browser-proven Jammy image and payload from TenkaCloud Actions run 49976248607. It does not change the default sqv or existing Noble opt-in. The optional path accepts only Ubuntu 22.04 on AArch64, the exact patched Ubuntu Security binary below, and the same three exact Debian signatures and canonical authenticated bytes as Noble. Jammy does not retry with another verifier upon failure.

## Verified package origin and local tests

- Ubuntu Jammy Security archive signed by Ubuntu archive key F6ECB3762474EDA9D21B7022871920D1991BC93C. InRelease snapshot measured at 2026-12-17 04:07 UTC, SHA256 da88e104d9e4241ab4a1b3586fcfe2270c0f33f4189ef3849c8e55cf3e7e81f0. The authenticated arm64 Packages.xz is 3,700,052 bytes, SHA256 8b72f352505b273893604d3ace04dd1807cd233240fc62c07fd1d9f0c0f650f0.
- Exact gpgv from source gnupg2, release 2.2.27-3ubuntu2.5 for arm64, not the older Jammy GA version. Dynamic loader /lib/ld-linux-aarch64.so.1 and highest requested symbol version GLIBC_2.34. The shipped Ubuntu 22.04 userspace provides the required libgcrypt, libgpg-error, zlib, bzip2 and glibc. Do not install, downgrade, substitute, or trust an unpinned package on the runner.
- The independently signed amd64 build of the same package version actually ran on the managed proof host. It returned all three exact VALIDSIG tuples. Its raw 138,612 bytes had SHA256 ed56aac47e7911e65ee63aae8d67e29f20e023f840e49f8ed037043a33de138a. Removing exactly the observed one terminal LF yielded the independently verified sqv body, 138,611 bytes with SHA256 8604eb6fba4e103b48f029f4d945e8c96d07a418b663de8386617d0b78bd3bcf. Removing any required certificate or modifying signed text failed. See gpgv-jammy-evidence.json for package and exact signature records.
- The verifier and source kit were tested on the official amd64 Jammy Python 3.10.12-1~22.04.19 extracted from signed Ubuntu packages (no installation), as well as Python 3.12. The sole compatibility change to hashing is ordinary SHA-256 with a 1 MiB streaming buffer and explicit byte ceilings. Confirm exact ARM64 execution on the protected runner before treating its receipt as proof.

## Protected runner smoke, then assemble

Reuse the existing source-only verification lane: ubuntu-22.04-arm, read-only GitHub token, checkouts with persist-credentials:false, no publish secrets, no upload/deploy. Use the current reviewed source-kit tree and verify its independent pins. Use the exact Jammy browser builder's inputs, build options and environment. Abort if the disk is not 112340992 bytes with SHA256 1ad01b3ef9d310ad603b8d8e4165c8a798ab98c43b3c3b21e16ea886fffee16e, or if the 2,755-byte runtime manifest is not SHA256 bc0ac6c58c205104f957ceea9ba5ac02bb7f8f21fa0ce5e9e1152eb31c91871a. Do not pin a new checksum or switch to the Noble disk if an independent build differs.

Before the Chromium-compatible staging command, extract this exact image with its reviewed fsck.erofs and generate DEBIAN-AWSCLI-NOTICE.txt from before-1.tsv and after-1.tsv using guest_notices.py. Copy that file to vendor/DEBIAN-AWSCLI-NOTICE.txt *before* stage.mjs. The wrapper will re-extract and compare bytes. Do not mutate an already tested runtime or reuse the checked-in summary used in the earlier Chromium recording. To combine browser and source evidence for precisely the same assets, run the browser check on the newly staged notice as well.

Smoke command to use after the disk extraction and staging (kit and base are the source-kit ci-debian and RUNNER_TEMP/cold-stock paths in the existing workflow):

~~~bash
set -euo pipefail
test "$(dpkg --print-architecture)" = arm64
grep -qx 'VERSION_ID="22.04"' /etc/os-release
export PATH="/usr/bin:$PATH" # stock Jammy Python; retain Go/Node runner paths
python3 -I -B -c 'import sys; assert sys.version_info[:2] == (3, 10)'
probe="$(mktemp -d "$RUNNER_TEMP/cold-jammy-gpgv.XXXXXX")"
curl -q -fsSL --proto '=https' --proto-redir '=https' --connect-timeout 15 --max-time 60 --max-filesize 133778 \
  https://ports.ubuntu.com/ubuntu-ports/pool/main/g/gnupg2/gpgv_2.2.27-3ubuntu2.5_arm64.deb -o "$probe/gpgv.deb"
test "$(wc -c < "$probe/gpgv.deb")" -eq 133778
printf '%s  %s\n' ea4ec4e469d0c4e437f36b758b783d646c2a437e9c8713cebcd7e5f6ee97d5f4 "$probe/gpgv.deb" | sha256sum -c -
dpkg-deb --fsys-tarfile "$probe/gpgv.deb" | tar -xOf - ./usr/bin/gpgv > "$probe/gpgv"
chmod 0700 "$probe/gpgv"
test "$(wc -c < "$probe/gpgv")" -eq 264968
verifier_sha=e8bad70745029fb1e2dc7edfa98cfd68bd6b551e14b1920fbb3d5efeffc01722
printf '%s  %s\n' "$verifier_sha" "$probe/gpgv" | sha256sum -c -
curl -q -fsSL --proto '=https' --proto-redir '=https' --connect-timeout 15 --max-time 120 --retry 2 --max-filesize 140421 \
  https://snapshot.debian.org/archive/debian/20261116T000000Z/dists/trixie/InRelease -o "$probe/InRelease"
printf '%s  %s\n' 0584fba32e13e0ab8285fb16c27adea1ec03a73669c18702821094fd6ca86675 "$probe/InRelease" | sha256sum -c -
python3 -I -B "$kit/verify_debian_release_gpgv.py" --jammy \
  --gpgv "$probe/gpgv" --gpgv-sha256 "$verifier_sha" --inrelease "$probe/InRelease" \
  --keyring-dir "$base/selected-guest/usr/share/keyrings" \
  | jq -e '.payloadSha256 == "8604eb6fba4e103b48f029f4d945e8c96d07a418b663de8386617d0b78bd3bcf" and
           (.primaryFingerprints | length) == 3 and .releaseReady == false'
bash "$kit/measure-ubuntu-source-only.sh" "$base/debian-qa" "$base/site/keep-it-cold" \
  "$base/site/keep-it-cold/practice/arm64-e2e-proof" "$base/input" "$GITHUB_WORKSPACE/product" \
  1991c369af9ebc89fb14da8643f819626fd07c50 685990091560177c24411081ac77c3ab62d1ec77 \
  "$GITHUB_WORKSPACE/simulator" --jammy-gpgv "$probe/gpgv"
~~~

All existing 556-member, signed Debian indexes and lock, runtime provenance, actual WASM, and notice constraints continue to apply. The receipt must report jammy-arm64-gpgv and the exact approved binary hash. The Jammy materialized archive digest is unmeasured here; the previous Noble receipt is not Jammy proof, even if separately measured archive bytes eventually match. None of these checks are final corresponding-source or redistribution clearance.

