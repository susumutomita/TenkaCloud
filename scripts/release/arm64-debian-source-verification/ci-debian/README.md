# ARM64 Debian CLI source assembly rehearsal

**External materials only. Do not promote or publish this kit as a complete source archive.** The source pack hash is intentionally absent until the final candidate disk, console and verified file bytes are materialized. This kit does not establish redistribution permission, browser correctness or source completeness.

## Exact inputs

| Component | Pin |
| --- | --- |
| Stock Unkernel | 8c60aa603a3e57e385b2abc7217702faf9a6cf81, tree d2a6cd6cd9a6d4f973ed8273f19203e3da8a8439. Canonical source archive pinned in sibling ci/source-inputs.json. |
| Stock Debian 13.7 EROFS | 77,791,232 bytes, SHA-256 15c80aff5089bf6cbcd82964bcecafa1bea5086aa526170bcbd4974b947cdf78. Unkernel guest/distro/debian/pins.sh pins debuerreotype/docker-debian-artifacts 5994ab615f09f401eef80676e152b497e2a7b3ba, trixie/slim/oci/blobs/rootfs.tar.gz SHA 247b26a4519187bec80e4b91bfca39d2882f58e608b9ac5a8d753f860823fad8. |
| Debian CLI | Snapshot 20261116T000000Z. 35 exact Debian packages / 21,076,868 bytes, awscli 2.23.6-1. Lock SHA-256 4ced1fba7abe1dd5125883e8c62a372fd1802ad227c1aeb41d18f8a6685bdd2c. |
| Simulator #915 | Merge 3db2a08c04175af48f28bb7baeb2adcd7fea255f, tree 36eca85acd6bb6237a8ff640a86ae93ba404b8ef. Parent 3dda2d98e83883d5d63f5c04b01695f57bc15cdc. Pin exact rebuilt JS/CSS/manifest and ARM64 simulator output. |
| Image recipe | Pin exact Ubuntu ARM64 build (4 KiB page ABI), actual patch to mktree PAX behavior, SOURCE_DATE_EPOCH/EROFS flags, host tools and versions, before/after DPKG TSV, two-image comparison, final disk SHA and inventory. No recipe digest pinned until the build owner selects the tested candidate. |
| TenkaCloud | Independently pin exact final commit and tree incorporating Debian schema 2, test and packaging code. Prior Amazon installer candidate is not the same tree. |

The trixie/main source and arm64 package indexes must match both known pins and the SHA256 table inside the observed InRelease, 140,421 bytes, SHA-256 0584fba32e13e0ab8285fb16c27adea1ec03a73669c18702821094fd6ca86675. Use sqv 1.3.0 (tested) with both pinned public Debian 13 archive/release certificates documented at https://ftp-master.debian.org/keys.html. Use the exact Debian archive keyring files corresponding to bytes in source_pins.py (from trusted debian-archive-keyring 2025.1 or the pinned image). Do not trust a new key simply because of its filename, change verification policy or ignore hash failures. All 35 binary and 81 source entries must match the appropriate signed indexes. The .dsc is authenticated as an archive object; its maintainer signature is not independently attested here.

## CI instructions (no deployment credentials)

1. In fresh Ubuntu ARM64 CI, materialize the audited rootfs/overlay out of the stock disk and exact .deb closure (35 additions, no upgrade/delete of stock 151), test and record final image/recipe SHA. Extract the **final** image read-only. Do not execute guest files to collect notices.
2. Assemble exact schema-2 runtime (7 payloads, /usr/bin/aws, no vendor tar or vendor notice). Reproduce stock browser console and isolation/semantic tests.
3. From this review directory, with the three original input locks still under sibling ci/, run:

```sh
python3 -B ci-debian/assemble_debian.py --plan
(cd ci-debian && python3 -B -m unittest -v test_recipe)
python3 -B ci-debian/guest_notices.py \
  --guest "$VERIFIED_GUEST_TREE" --before "$BEFORE_DPKG" --after "$AFTER_DPKG" \
  --output "$RUNNER_TEMP/debian-guest-notices"
install -m 0644 "$RUNNER_TEMP/debian-guest-notices/DEBIAN-AWSCLI-NOTICE.txt" \
  "$RUNTIME/DEBIAN-AWSCLI-NOTICE.txt"
notice_sha="$(sha256sum "$RUNTIME/DEBIAN-AWSCLI-NOTICE.txt" | cut -d ' ' -f 1)"
python3 -B ci-debian/assemble_debian.py \
  --runtime "$RUNTIME" --simulator "$SIMULATOR_CHECKOUT" \
  --simulator-tree 36eca85acd6bb6237a8ff640a86ae93ba404b8ef \
  --debian-keyring-dir "$DEBIAN_PUBLIC_KEY_DIRECTORY" \
  --guest-notice-sha256 "$notice_sha" \
  --output "$RUNNER_TEMP/external-inputs.tar"
```

For the browser-proven Ubuntu 22.04 ARM64 route, [GPGV_JAMMY.md](GPGV_JAMMY.md) documents the separate --jammy-gpgv PATH opt-in. Use the runner's Python 3.10 with bounded streaming SHA-256; no new interpreter or host package installation is needed. As before, the same-runner wrapper compares the generated notice, re-verifies all runtime and source pins and does not publish.

The default verifier is still sqv. On a protected Ubuntu 24.04 ARM64 runner only, after the explicit smoke in [GPGV_NOBLE.md](GPGV_NOBLE.md), append --noble-gpgv /absolute/path/to/gpgv to the assembler or the same-runner source-measurement wrapper. The only accepted binary is the reviewed Noble ARM64 digest; there is no automatic fallback, and the authenticated metadata and 556 source members do not change. The rehearsal receipt records the selected verifier.

Omit --output for a hash-only rehearsal. The guest notice tool checks all 186 packages and all resolved source path/copyright records from the provided image tree. Its receipt cannot prove by itself that the tree belongs to the final EROFS: bind both receipts through the image job. Keep the DPKG source/version inventory and notice map in the separate verified build recipe. Hand the emitted distinct external archive digest/size to independent review, not a self-approved receipt.

## Archive shape

Prior materials had 469 entries (SHA 78334801225e86c833f07e938b8a21f8d920362f9a9f08e9fb083c901e323469). New planned archive has 556 external-only entries.

- Remove aws-cli-2.31.0.tar.gz, AWS-CLI-LICENSE.txt and AWS-CLI-THIRD-PARTY-LICENSES.txt. No vendor installer or obsolete CentOS audit components.
- Keep 354 original Debian source objects for 106 distinct source-version pairs, 63 other upstream inputs, and 46 unchanged notices. Unchanged SHA pins remain strict with the regenerated #915 bundle. An unexpected license-file hash is a new review, not an ignore.
- Add 81 source objects (including Debian-listed .asc files) for 28 disjoint exact source-version pairs, the profile and locked .deb evidence, 3 signed-index materials, 3 SHA-verified EROFS host-tool sources, plus generated DEBIAN-AWSCLI-NOTICE.txt. First member pins/profile.json profile debian-awscli-2.23.6-1-arm64; second pins/debian-awscli-2.23.6-1-arm64.lock.json.

## Remaining release evidence

- Final build receipt needs exact tests/prerequisites, disk SHA and filesystem/source manifest, immutable product and Simulator sources, notices, Debian binary/source pairs, QA→release recipe diff and no untracked build source. Staged schema 2 must pass real browser flow including S3/IAM/Lambda, same saved state, clear/retry and startup; test same-project Pages preview and rollback independently.
- Exact final Go runtime/module sources: previous static ARM64 helper and simulator binaries used Go 1.26.12, 16 modules in simulator. Scan actual binaries with go version -m, match module/version/h1 to commit go.sum, verify each module source and archive bytes with exact commands/flags. If same toolchain, https://go.dev/dl/go1.26.12.src.tar.gz SHA 7ba849c2d7d0c485c79be44670a3693106e6c16adb373d8d50f92f5bd1003c01 from Go's official downloads index. Old archive shipped a Go notice, not these sources. 
- Verify exact Console dependencies/assets, JS/CSS source and manifests, fonts/icons, Go-generated and embedded data, libinjection, botocore, Azure/GCP specs, WASI Python/SQLite and standard library components. Debian Python is not browser WASI Python.
- Reconcile full Unkernel WASM/SDK and statically linked source inputs from immutable image/build flags including pinned kernel config/patches, build LLVM ca7933e47d3a3451d81e72ac174dcb5aa28b59d1, and unchanged remaining dependencies. The original two compiler-rt subtree archives do not cover that distinct LLVM revision.
- Corresponding-source archive must include exact build/control/installation recipes and remain within the 1 GiB publisher limit end-to-end (including independent additional source packs). Stage and verify archive delivery in the same isolated Pages project before any production switch. A digest match is not source/rights clearance. Keep fallback intact and never drop required sources to meet an asset budget.

Local evidence only: static lock profile, clean fixture tests, signed small Debian metadata check, 3 build-tool source digest comparisons in memory. No source archive was materialized here. No product edits, desktop use, public writes, or deployments.
