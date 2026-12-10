# Keep It Cold practice mode

Practice uses the same kitchen, timer, temperature, and AWS/terminal panels as the guided exercise. The terminal runs inside a browser-local Linux guest. The AWS panel connects only to a loopback TenkaCloud Simulator in that guest. It does not use an AWS account, real credentials, or the participant's host shell.

The terminal contains the start-of-incident copy of the controller at `app/index.py` and the exercise logs under `logs/`. Changes are made in the Lambda console, and recovery checks the current revision, the maintained 4°C setpoint, the forwarded measurement, and native defensive settings. This fixture uses a deny-only temporary IAM role policy, not a real or simulated leaked secret. It does not recreate any compromise.

## Production Pages input

The production build reads the verified runtime from `practice/release/` (including its
`manifest.json`) and the related source archive from `practice/release-sources/`. If the
runtime is absent, Pages builds the guided mode only. If the runtime is present and its
source archive or notices are missing or mismatched, the build fails instead of showing
a broken Practice entry.

For an already verified corresponding-source archive named
`corresponding-sources.tar.gz`, split it in order into 20 MiB parts named
`corresponding-sources.part-00`, `corresponding-sources.part-01`, and so on. In the source
directory, `SHA256SUMS.parts` must list the exact part digests in order and
`SHA256SUMS.archive` must pin the complete archive. The runtime's
`THIRD_PARTY_NOTICES.txt` must have the lines `Corresponding sources: ../../sources/`
and `Source archive SHA-256: <digest>` with the verified full archive digest.

The build serves the checksums, parts and instructions at `/keep-it-cold/sources/` so
reviewers can reconstruct and check the same archive. Verify the archive contents and
licences separately before adding the final notices. Checksums do not establish that
the supplied source is complete.

## Build and acceptance

- Build the 32-bit guest tools with Go 1.26.3 via `build/build-guest-tools.sh ASSET_DIRECTORY`. The only source of the starter is `guest/seed/controller.py`; the binary and the terminal file come from that same file.
- Validate the guest tools with `(cd guest; GO111MODULE=off go test ./...)` and the browser bridge/eligibility contract with `node --test *.test.mjs`.
- Configure the pinned Buildroot source using `build/configure-bootlin.sh BUILDROOT_DIRECTORY OUTPUT_DIRECTORY`. Use `build/cache-pinned-queue-header.sh DOWNLOAD_DIRECTORY` only if the original NetBSD link fails. The alternate source must match the existing hash byte for byte. The guest's serial shell starts only after the private v86 filesystem is mounted.
- Verify each release asset's corresponding source, licence notices and checksum, then package the allowlisted files and their exact SHA-256 hashes. Keep all QA artifacts out of the production pack. The staging task intentionally hides the Practice entry until a valid release pack is present.
- Run `node build/check-practice-guest.mjs VERIFIED_PACK_DIRECTORY RELEASE_KERNEL` against the exact binaries. That checks real guest commands and Simulator readbacks; it does not replace the first-time desktop and mobile browser walkthrough.
- In the browser walkthrough, use the guided mode through 100 points, open Practice from the result, and verify that the page retains the same layout. Prove that applying only the Lambda correction does not clear the scenario. Then check that the final corrections produce observed recovery. Run the repository's required CI unchanged before merging, and verify the published URL afterward.
