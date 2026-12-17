# Optional strict gpgv verifier for the protected source-only job

Do not replace the existing sqv path automatically. The assembler's explicit --noble-gpgv PATH option and the same-runner wrapper's optional trailing --noble-gpgv PATH are restricted to Ubuntu 24.04 ARM64 and the exact ELF hash below. It never changes any release selector or publishes anything.

## Verified boundary

Both Noble package indexes and the selected .deb artifacts were verified through the official Ubuntu 2018 archive signer over the immutable Noble release table. Ubuntu release certificate F6ECB3762474EDA9D21B7022871920D1991BC93C. Objective local evidence: successfully ran signed Noble amd64 gpgv 2.4.4, in an isolated process with signed Noble libassuan sidecar (temporary only, no installation) on the managed x86_64 computer; decoded exact three statuses, checked all four failure cases, and compared both engines' byte streams. The ARM64 artifact from the same Ubuntu source/version was verified and inspected (AArch64 ELF, dynamic loader, maximum required GLIBC_2.38). ARM64 execution still needs the small smoke on the genuine Noble hosted runner. Do not use this Noble binary on 22.04.

The chosen Debian InRelease needs both exact Trixie primaries. Its third existing signature is Bookworm automatic and is independently pinned only because the exact gpgv command reports unknown signatures as a nonzero exit. No single signature can substitute for another. The new verifier enforces gpgv exit 0, no rejected status, all exact signing tuples, exact signed file SHA-256 and exact emitted bytes. GNU gpgv emits one final LF more than sqv; require both exact observed SHA-256s and normalize **only** that one LF. Mutating the payload was rejected; omitting any cert was rejected.

## Native smoke, independent of Chromium

Only process the immutable signed release shown here, not new or untrusted documents. The source integration accepts only this independently reviewed Noble baseline ELF hash. Do not downgrade or install a package on the host, and do not broaden the allowed hash to match another package without separate review. If the runner already provides the exact baseline executable hash below, use it in place. Otherwise this bounded **extract-only** route supplies the same baseline binary from its verified Ubuntu .deb without installing or downgrading anything. Use compatible Noble ARM64 system libraries (package dependency details are in gpgv-evidence.json).

```sh
test "$(dpkg --print-architecture)" = arm64
grep -qx 'VERSION_ID="24.04"' /etc/os-release
work="$(mktemp -d "$RUNNER_TEMP/cold-source-gpgv.XXXXXX")"
curl --fail --silent --show-error --location --proto '=https' --proto-redir '=https' \
  --max-time 40 --max-filesize 149882 \
  https://ports.ubuntu.com/ubuntu-ports/pool/main/g/gnupg2/gpgv_2.4.4-2ubuntu17_arm64.deb \
  -o "$work/gpgv.deb"
printf '%s  %s\n' cf7dab0cead51db4dbc5b9a91a33537d11b29cf040d9f269bc3fdaba58b889e1 \
  "$work/gpgv.deb" | sha256sum -c -
dpkg-deb --fsys-tarfile "$work/gpgv.deb" | tar -xOf - ./usr/bin/gpgv > "$work/gpgv"
chmod 0700 "$work/gpgv"
printf '%s  %s\n' aa64c9711950d5f6fe3bbc7aecb0fb661e7f57b255939991eb541e0346e2ae25 \
  "$work/gpgv" | sha256sum -c -
python3 -B "$REVIEW/ci-debian/verify_debian_release_gpgv.py" \
  --gpgv "$work/gpgv" \
  --gpgv-sha256 aa64c9711950d5f6fe3bbc7aecb0fb661e7f57b255939991eb541e0346e2ae25 \
  --inrelease "$PINNED_TRIXIE_INRELEASE" \
  --keyring-dir "$EXACT_GUEST_TREE/usr/share/keyrings"
```

Supply the reviewed 140,421-byte Debian InRelease from the source-only job, SHA-256 0584fba32e13e0ab8285fb16c27adea1ec03a73669c18702821094fd6ca86675. Borrow the three named public keys from the exact guest's base debian-archive-keyring 2025.1 as pinned by the verifier. The verifier writes only isolated temporary public keyrings. No credentials, packages, private keyrings, or release writes.

## Integration boundary

Only after native smoke and independent review, append --noble-gpgv PATH to opt into this already wired branch. The code passes exactly the canonically verified body into the unchanged validate_metadata parser. Never retry with a different verifier because signature verification failed. Retain the exact native binary and output receipt SHA and maintain all 556 source input, runtime inventory, source/license and independent release gates. A successful byte-for-byte signature test is not a source archive approval.

Sources: Ubuntu Noble archive (https://packages.ubuntu.com/noble/gpgv), Debian archive public fingerprints (https://ftp-master.debian.org/keys.html). This alternate does not modify the previously pinned handoff package.
