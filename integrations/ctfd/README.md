# CTFd integration

[日本語](README.ja.md)

CTFd displays challenges, authenticates participants and records flag attempts,
solves and scores. Its TenkaCloud challenge type starts and stops the participant's
existing on-demand Docker environment through TenkaCloud's participant API.
The plugin runs inside CTFd and uses its existing `Challenges.connection_info`
column for the TenkaCloud problem ID. For imported events two tables map challenge IDs to checkpoints and accounts to teams. Neither contains keys or session tokens.

## Try the sample

Use a disposable, single-user Linux machine. Install the tools listed below, `make`, Python 3.11 with `venv`, and Chromium. The Docker daemon must run locally and support sharing the Linux host network. Leave loopback ports 5174, 5175 and 8097 free. Do not start `make local` first. Run these commands from the TenkaCloud root. Omit `--interactive` on a machine without a display.

```sh
make local-build
python3.11 -m venv /tmp/ctfd-trial
. /tmp/ctfd-trial/bin/activate
python -m pip install requests pexpect playwright
python rust/fixtures/ctfd_local.py rust/target/local/tenkacloud --image 3.8.9 --interactive
```

If you have already built this branch locally, you can skip `make local-build` and use the path to that executable in the last command. The trial uses a new temporary data directory for each run.

The last command starts both services, runs the CTFd setup wizard in Chromium, imports a sample, registers a temporary participant and reopens the exercise without another key prompt. With `--interactive`, keep the challenge dialog open and press Enter in the terminal within an hour to submit the sample answer and clean up. Without it, the trial submits the answer and cleans up automatically. The build, Python environment and Docker image cache remain for another run.

Append `--teams` to create a team during registration. To try recovery during play, add `--recover` in individual or team mode. The trial stops the local host, retries once it returns, then restarts the disposable CTFd container. It signs in again and enters the team key again because the server session was lost.

For a separate run, use `--update` in place of `--recover`. After scoring, the host extends the deadline and adds a second sample. The trial verifies that opening the challenge list updates the deadline, then imports the revised file and checks that both challenges appear and the score stays at 100.

To use the organizer console, add `--organizer en` or `--organizer ja` instead of `--update`. Chromium opens the local organizer link, creates the event, starts play, sets the deadline and downloads the file for CTFd. It reads temporary team keys from the browser's event creation response. After scoring it extends the deadline, adds a sample, imports the updated event and confirms removal in the console.

Add `--capacity` to that run for two participants sharing one available slot. The first starts the sample. The second waits with the dialog open while the first stops their own environment. The second starts automatically when the slot is available. A stop retains the environment and its data. It does not reset the sample. Final teardown removes both environments.

To see a failed startup, replace `--capacity` with `--startup-retry`. Only the temporary sample exits during a 90-second maintenance window. The trial checks both notices and retries once the window ends. Cache the image first so setup finishes in time.

For a separate trial, append `--offline-update` to the `python rust/fixtures/ctfd_local.py` command above. The organizer saves the extended schedule before the host stops. CTFd keeps the original deadline until the organizer imports the saved file while the host is offline. The trial then restarts the host and checks the score and cleanup.

In another run of `python rust/fixtures/ctfd_local.py`, replace `--offline-update` with `--rehearse` to try the sample before the start. The scheduled event stays two hours in the future. An administrator starts a separate rehearsal environment, stops it, and starts it again without entering the key twice. Stopping retains data. The administrator submits the sample in preview and checks that standings remain empty. The trial removes the rehearsal first, verifies that the scheduled event is still ready with the same times and challenges, then removes that event too. To start with fresh sample data, run the disposable trial again. There is no participant reset action.

Use `--image 3.8.2` to test the older version. The trial builds from the pinned official image, adds this plugin and shares the Linux host network so CTFd can reach the private participant API. It binds only to loopback and uses CTFd’s test configuration. Chromium creates a temporary organizer and registers a temporary participant for ordinary play. Never use it on a shared host or with real data. For a native run, extract an unconfigured [CTFd 3.8.9](https://github.com/CTFd/CTFd/archive/refs/tags/3.8.9.tar.gz) next to the checkout, install its dependencies with `python -m pip install -r ../CTFd-3.8.9/requirements.txt` and replace `--image 3.8.9` with `../CTFd-3.8.9`.

## Start on Linux

Install [Docker Engine with Compose](https://docs.docker.com/engine/install/), Git, a C compiler and [rustup](https://rustup.rs). Use this branch of TenkaCloud. Release v3.3.0 predates the import file. Run `make local` from the checkout root and use the organizer screen that opens. See [building from source](../../CONTRIBUTING.md).

Follow [CTFd installation](https://docs.ctfd.io/docs/deployment/installation/) on the same Linux host. Run CTFd directly on the host so it shares the private loopback listener.

## Install

Plugin tests cover CTFd 3.8.2 and 3.8.9. Copy the `tenkacloud` directory beside CTFd's existing
plugins and restart CTFd. CTFd already provides Flask, SQLAlchemy and requests.
Set the non-secret `TENKACLOUD_PARTICIPANT_URL` environment variable on the CTFd
process to the participant API base: the `Participant portal` origin that
`tenkacloud start --details` prints plus `/api`, which is `http://127.0.0.1:5175/api` with the default
`make local` ports.
The local host listener requires the `/api` suffix. Run CTFd on the same machine
and use the private loopback listener. Remote endpoints are rejected.
Only the operator controls this URL; participants cannot select an
upstream, team ID, event ID, job ID or arbitrary API route.

Sign in to the organizer console, then open [/events/new/ctfd](http://127.0.0.1:5174/events/new/ctfd)
on that same origin. Select a supported Docker problem, expand **Other settings**
and **Advanced: external scoring (CTFd)**, then check the CTFd option before creating the event (`scoringAuthority: "external"`). This fixed choice accepts Docker exercises with one or more answers. A service
in a cloud offers no such choice: it runs no Docker, and CTFd cannot reach it privately.
Do not publish the TenkaCloud participant listener through a proxy or tunnel.
Evaluation requires a private loopback bind, an actual loopback socket peer,
no advertised/proxy listener configuration and no forwarding headers.
The CTFd process must share the host loopback network namespace; bridged
CTFd containers and remote CTFd processes are not supported by this mode.
This mode does not configure public hosting for CTFd or exercise gateways.
Keeping the control API private prevents contestants calling the verifier directly
to bypass CTFd attempt limits. The host operator is trusted; do not run contestant
shells on the host. Remote CTFd requires a separately approved server identity.

After creating the event, copy its ID from the event page to the non-secret CTFd environment variable `TENKACLOUD_EVENT_ID` and restart CTFd. A key from another event is rejected even when that event assigns the same problem.

Existing native events and omitted settings retain native scoring and cannot use
`evaluate`; CTFd-scored events reject native submissions and hint purchases
before runtime calls or receipt reuse. Configure prerequisites in CTFd; host
progression gates cannot be configured for these events.

## Import an event

1. Use a dedicated CTFd installation with server-side sessions. Choose the language and individual or team mode before importing. Keep that mode for the event.
2. In the organizer console, prepare the environments and schedule the start and end. Download **Download file for CTFd** in the event overview. The file contains hints and solutions. Keep it private.
3. In the CTFd admin panel choose **TenkaCloud**, select the file, then **Import challenges and times**. Import replaces the site-wide competition times. Existing descriptions and points stay as edited. Check both clocks before play.
4. Check that the expected challenges appear. Each checkpoint gets its own points, hints and solution. Checkpoints share one environment. A solution becomes available after its own challenge is solved. A shared multipart solution is omitted. CTFd has no wrong-answer deduction. Paid hints require enough points.
5. Copy the keys from the Teams tab or the list shown at creation. Give each account or team a distinct team key in private. Each person enters the key in a challenge dialog. Choose **Start environment**, wait for **Open environment**, and submit the answer in CTFd. The first successful sign-in associates the team with the CTFd account. A short-lived token is held only in the CTFd server-side login session. Login again after expiry or signing out.

## Rehearse as the organizer

1. Keep the scheduled event in the future. Import it and look for **Organizer rehearsal** in the CTFd admin panel. Check which challenge is listed. The link previews the first imported challenge, so use a harmless sample for this trial.
2. In TenkaCloud create a separate one-team event with the same sample and external scoring. Start only that event. Keep its team key private. This is a regular team key for the separate event, used only by the organizer. The plugin does not create the event or issue a special key.
3. Leave `TENKACLOUD_EVENT_ID` set to the scheduled event. Set `TENKACLOUD_REHEARSAL_ID` to the separate event ID and restart CTFd. Only event IDs go into these settings.
4. Sign in as a CTFd administrator. Before the scheduled start, select **Try before the start** and enter the separate team's key. The link means the ID is configured. Confirm that the rehearsal is running in TenkaCloud. Submit in preview and check that the standings have not changed.
5. End the rehearsal event in TenkaCloud and tear down only its environments. Unset `TENKACLOUD_REHEARSAL_ID`, restart CTFd and confirm the scheduled times again. The scheduled event and its teams stay in place.

## Check an extension

Set the new end in TenkaCloud. Compare it with the **CTFd schedule** in the plugin's admin panel, shown in UTC. A linked participant with a valid session refreshes the deadline by opening challenges or standings. After the old deadline, opening an imported challenge directly also checks for an extension. This works only for a running event with the same start time.

When the host is unreachable or nobody is connected, CTFd keeps its last deadline. There is no background connection. Download the updated file from the event overview and import it again in the same admin panel. A file saved after the change also works while the host is offline. If you do not have it yet, reconnect first. Confirm both the host connection and the new deadline in CTFd before asking participants to resume. The host must be running to start environments or check answers.

## If CTFd is unavailable

After a restart with the database intact, sign in again. Check the imported challenges, standings and both times in **CTFd schedule**. The participant may need to enter their own team key again.

If the database is lost, pause play and keep the original event and its environments. Restore CTFd from the organizer's backup before reopening the competition. Check the teams, links to the event, scores and times. If no backup is available, tell participants what was lost before deciding how to proceed.

The event file contains challenge definitions and times. Importing it into an empty CTFd will not recover registrations, team assignments, submissions or points. The local host still owns the environments. Check its teardown schedule while resolving the outage.

## Before and during play

- The overview estimates the shortfall if each team starts the largest exercise simultaneously. It does not reserve capacity. If the estimate shows a shortfall, tell teams when to start in smaller groups. The event has one shared schedule.
- With the default limits, an idle host has 12 environment slots and a 4,096 MiB budget. The sample uses 512 MiB of that budget per team, so at most eight copies fit. Check the actual machine separately before relying on this upper bound.
- The automated 40-team test uses simulated host responses. In a separate local trial with one slot, one of 40 registered teams started the sample and the other 39 saw the capacity message. This does not establish capacity for 40 running environments.
- At capacity, keep the challenge open to retry every ten seconds for up to one minute. **Stop waiting** cancels those retries. There is no reserved place in a queue. If the slot is still full, try again at the time announced by the organizer.
- To add exercises, use the Problems tab in TenkaCloud, save a fresh file from the overview and import it into the same CTFd.
- After a rejected key, the account or team waits ten seconds to retry. Duplicate assignments appear in the admin roster for 15 minutes. Multiple workers require a shared CTFd cache.
- The admin roster shows the latest observed environment failure for up to 15 minutes. It clears when that problem is observed running again. No diagnostic text from the host is displayed.

Previously created manual challenges keep their single-answer behavior. They require a key in each dialog. Existing CTFd flags are used only for manual challenges. Every environment link is requested for one problem. A state check issues no link. The host checks the participant session again for every action.

Stopping uses the existing non-destructive participant operation: containers
and their data are retained for restart. New local externally scored events default to removal 24 hours after the end while the host is running. The deadline follows extensions until you change or cancel it in the schedule. The overview shows the outcome. CTFd retains scores. For immediate cleanup the organizer ends the TenkaCloud event
and removes its owned environments using TenkaCloud's existing teardown. Confirm teardown is complete before running `make down`.
Deleting a CTFd challenge never implicitly deletes Docker or cloud resources.

## Boundaries

- CTFd owns scoring. The authenticated `/portal/me/problems/{problemId}/evaluate`
  route returns the running Docker verifier's boolean verdict and
  never writes host scores, snapshots, receipts or progress. This supports the
  existing per-team generated flag. CTFd stores attempts, solves and configured
  points. Transport failures do not become wrong submissions or consume the
  UI's maximum-attempt count. CTFd's request-rate protections still apply.
  Multipart requests include the pinned checkpoint ID. Shared Battles are excluded.
- Participant-driven start/stop is supported for existing on-demand Docker
  jobs. AWS provisioning and teardown are organizer operations today and are
  not exposed by this plugin. No new cloud or administrator credential is
  configured. Those additional capabilities need a separately reviewed,
  scoped contract and explicit approval before new secrets or persistent
  access are introduced.
- CTFd visibility, prerequisites, account verification, team membership,
  event time, pause and CSRF checks precede upstream access. TenkaCloud still
  checks its own key, event, team ownership, progression and resource limits.
- Upstream redirects and environment proxies are disabled. Errors do not
  forward raw upstream bodies, exception text or secrets. Responses contain
  only environment status and that problem's HTTP(S) exercise links.
- TenkaCloud limits invalid credentials by remote address. CTFd requests share
  a source address; repeated wrong keys can temporarily rate-limit that source.
  The plugin does not bypass that protection. Do not log request bodies at a proxy.

## Verification

Run `sh integrations/ctfd/verify-local.sh` from the repository root with Docker. It uses both official CTFd images and disposable test databases. The participant API answers with synthetic data. It does not launch a real exercise.

The official challenge type contract is documented in
[CTFd's plugin guide](https://docs.ctfd.io/docs/plugins/challenge-types/).
Tests use its real Flask application and isolated data. They never use customer
data, existing host state or AWS.

For an isolated development copy, obtain official CTFd 3.8.2 commit
`d6fc367187fc49134cfffe89fd1523162d29836a`, place an unversioned runtime copy at
`.cache/ctfd/run`, install its requirements in `.cache/ctfd/venv` using Python
3.11, and copy this plugin to `.cache/ctfd/run/CTFd/plugins/tenkacloud`.

```sh
SECRET_KEY=ephemeral-test-key PYTHONPATH="$PWD/.cache/ctfd/run" \
  .cache/ctfd/venv/bin/python -m unittest discover -s integrations/ctfd/tests -v
```
