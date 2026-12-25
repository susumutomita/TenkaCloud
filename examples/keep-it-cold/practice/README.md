# Keep It Cold practice mode

Practice uses the same kitchen, timer, temperature, and AWS/terminal panels as the guided exercise. The terminal runs inside a browser-local Linux guest. The AWS panel connects only to a loopback TenkaCloud Simulator in that guest. It does not use an AWS account, real credentials, or the participant's host shell.

The terminal contains the start-of-incident copy of the controller at `app/index.py` and the exercise logs under `logs/`. Changes are made in the Lambda console, and recovery checks the behavior of the current revision, the maintained 4°C setpoint, the forwarded measurement, and native defensive settings. The starter refuses inventory searches after the recorded incident. The commented repair binds the search term separately to SQLite; it never executes a vulnerable query. The incident record contains only the ID of an inert key listed by the local IAM simulator. Recovery requires that exact key to be inactive as well as all four S3 public-access blocks. This does not recreate the compromise or use any signing credentials.

Saving code and judging it are separate steps. The Lambda editor deploys any
non-empty UTF-8 source of at most 16 KiB for the current revision, including code
that does not work. A refused deployment says "Not deployed" and why: a newer
revision exists, or the format or size is not accepted. The behavior the function
must keep is written at the top of `guest/seed/controller.py`, which the player
reads in the editor and in `app/index.py`. The recovery check never compares the
text of the code. It runs the saved revision in one Python process under controlled
settings and looks at each result: varying valid readings are forwarded, readings
outside the specification are refused, 70°C and maintenance mode are not reported as
ready, known items are found and unknown names are not. One more reading uses the
live settings and becomes the kitchen notice. Printed text and a fixed success
response do not pass. The interpreter sees only read-only files inside the page and
the two SSM values. It has no network, host file or credential access. Exceptions, code that ends the
process, more than 10 seconds and too much output are failures of the function. A
runtime that could not start is reported as not verified instead.

Every attempt starts with a choice: with hints or without hints. Both use the same
incident, evidence, recovery conditions and score. With hints, short guidance opens
once at each stage (first response, changes on the AWS side, containment, recovery).
It waits while the player types and can be reopened. The recovery check then lists
each item as done, not done or not verified. Without hints there is no guidance, and
the verdict is only "not cleared" or "could not be judged". The clock stops while the
first notice or a hint is open. A retry returns to the choice and starts a new guest,
so nothing carries over.

The case memo is optional. Its text and evidence copies stay in the page's memory.
They are not stored, sent or scored. An evidence copy is one read-only request for the
function revision, settings, S3 flags, access key states, logs and event history. A
part that cannot be read is shown as unreadable, not as empty. After the exercise, the
debrief builds its timeline from the recorded events and a final read of the state.

The browser panel opens the canonical TenkaCloud Simulator Home and service navigation,
not a separate menu. Its services are Lambda, S3, IAM users, CloudWatch (Logs only) and CloudTrail (event history only).
Home does not call the guest. The Lambda page and any pending reads or unsaved edits
are kept when returning to Home. In S3, select the exercise bucket, open
**Permissions**, then edit and save **Block public access (bucket settings)** using
the standard confirmation. The pinned Simulator panel reads and saves the same
bucket configuration that recovery checks. Only the fixed exercise bucket is
visible. Open `incident-report.txt` in Objects to see the IAM user and key ID. In IAM, open **Users** and inspect **Security credentials** for that user. Deactivate the exact key named in the report. The exercise does not expose arbitrary S3 objects or IAM API actions through the console bridge.

In **CloudWatch**, open `/tenkacloud/keep-it-cold`, then `app.log`,
`aws-changes.log` or `cloudtrail-events.log`. Refresh to read the newest events from the same guest.
The three files under `logs/` also receive these events. Initial messages describe
the exercise fixture. Later events record successful setpoint changes, Lambda
source saves, storage and role changes, and reopening. These are explicit
exercise events, not automatic Lambda execution logs. No shell input, function
source, or tokens are logged. The browser has no log write or delete operation.

**CloudTrail** shows the event history: the newest 50 records of `cloudtrail-events.log`
in the shape of a `LookupEvents` response. The records are synthetic. They start with a
routine deployment, the bucket setting that was turned off, the function update and the
setpoint change made with the exposed key, and a routine change made with the same
user's other key. After that, only the player's own changes are added: cooling, S3
settings, access key status, function code and reopening. Addresses come from the ranges
reserved for documentation, and parameter values are hidden. Reading an S3 object is a
data event and is not recorded, so the exercise never claims that the report file was or
was not read. A failed read is shown as an error, never as an empty history.

The ARM64 edition has no `cloudtrail-events.log`. Its history is the one the Simulator
keeps: the setup supplies the same five starting records through the operator-only
control, marked `"additionalEventData": {"synthetic": true}`, and the Simulator records
every later call, whether it comes from the stock console or from the AWS CLI. The
**CloudTrail** page, `aws cloudtrail lookup-events`, the evidence copy and the debrief
therefore read the same events. The browser sends one typed lookup to the guest; it
cannot add, change or stop records. The bucket and the parameters are created by a
CloudFormation stack, which the Simulator does not record, so the setup leaves no trace
in the history. This needs a Simulator with supplied events, `PutParameter` events and
the embedded event history page, which the pinned one has.

The ARM64 edition needs a browser with JSPI: Chrome or Edge 137, Firefox 153, Safari 27,
or a later version. Any other browser is told so before it downloads the Linux system,
and is offered the beginner edition instead.

Measured on 2026-12-25 in desktop Chromium, on a 4-core x86-64 machine with a local
server and a base disk that has no AWS CLI: ready to play 63 to 65 seconds after the
start button (three runs), 140 MiB downloaded by then (106 MiB of it guest programs), and
about 1.6 GiB of memory for the whole browser. The complete candidate took 99 seconds
from opening the page on the ARM64 runner that qualifies it. No phone has been measured.

To rebuild the browser UI, use Go 1.26.3 and install the lockfile dependencies in the exact pinned
Simulator checkout's `tools/console`, then run `./bundle-console.sh SIMULATOR_CHECKOUT OUTPUT_DIR`.
The integration overlay in `build/embedded-console.patch` removes the unavailable
standalone API reference in embedded mode and keeps language changes inside the panel.
The `build/embedded-logs.patch` overlay limits the Logs view to read-only actions.
The `build/embedded-trail.patch` overlay lists CloudTrail for the exercise's own event history page.
The Simulator checkout itself stays unchanged. Validate the resulting UI and navigation
with `node build/check-console-workspace.cjs OUTPUT_DIR` using TenkaCloud's dependency install.
The pinned release already supplies the exact upstream source and lockfile.
Pages verifies and rebuilds the embedded console from those source bytes, then
publishes the generated UI, license notices and this integration source alongside
the original VM and corresponding-source archive. The two rebuilt first-party
guest tools must match `build/logging-guest.sha256`. Regenerate these hashes only
after validating updated binaries with `build/check-practice-guest.mjs`. The Lambda editor uses the
standard single Deploy action; ZIP upload is not supported in this exercise.
The Test tab runs the saved training handler against a read-only snapshot in the
browser Worker. It does not change the kitchen, publish a measurement, or save
logs. An exception is shown as a failed execution with `errorType` and
`errorMessage`, and the optional log tail shows what the function printed.
Deployment and response classification are separate from scoring.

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

The advanced edition's opening screen links to this page (`/keep-it-cold/sources/arm64/`
for the 64-bit edition). Each page also lists the license texts and notices served with
that edition.

The separately pinned ARM64 image uses the Debian awscli `2.23.6-1` package
at `/usr/bin/aws` and retains the Debian package notices inside the disk.
The ARM64 payload manifest is format 2; it does not carry an AWS CLI
installer. Include `DEBIAN-AWSCLI-NOTICE.txt` in the packaged runtime
and provide the matching sources for the added Debian packages with the
guest sources. This does not change the existing 32-bit pack or enable
the ARM64 selector; activate it only with separately verified release bytes.

## Build and acceptance

- Build the 32-bit guest tools with Go 1.26.3 via `build/build-guest-tools.sh ASSET_DIRECTORY`. The only source of the starter is `guest/seed/controller.py`; the binary and the terminal file come from that same file.
- Validate the guest tools with `(cd guest; GO111MODULE=on GOPROXY=off go test ./...)` and the browser bridge/eligibility contract with `node --test *.test.mjs`.
- Configure the pinned Buildroot source using `build/configure-bootlin.sh BUILDROOT_DIRECTORY OUTPUT_DIRECTORY`. Use `build/cache-pinned-queue-header.sh DOWNLOAD_DIRECTORY` only if the original NetBSD link fails. The alternate source must match the existing hash byte for byte. The guest's serial shell starts only after the private v86 filesystem is mounted.
- Verify each release asset's corresponding source, licence notices and checksum, then package the allowlisted files and their exact SHA-256 hashes. Keep all QA artifacts out of the production pack. The staging task intentionally hides the Practice entry until a valid release pack is present.
- Run `node build/check-practice-guest.mjs VERIFIED_PACK_DIRECTORY RELEASE_KERNEL` against the exact binaries. That checks real guest commands and Simulator readbacks; it does not replace the first-time desktop and mobile browser walkthrough.
- In the browser walkthrough, use the guided mode through 100 points, open Practice from the result, and verify that the page retains the same layout. Prove that applying only the Lambda correction does not clear the scenario. Then check that the final corrections produce observed recovery. Run the repository's required CI unchanged before merging, and verify the published URL afterward.
