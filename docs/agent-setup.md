# Set up TenkaCloud for someone

Use the same commands as a person would. Answer in their language. Ask whether to host locally or in their cloud if they have not said.

- Never read or print a key file, organizer key, sign-in link or token. Never use a pseudo-terminal, log or file to get at them. Do not ask the person to paste secrets.
- Never remove a service or database unless the person explicitly requests it and confirms the target and consequences.
- Never use `--yes` before the person agrees to the exact account, plan and costs you show them. Ask again if anything changes.

## Host in their cloud

1. Run `tenkacloud version`. If missing, ask permission before running `brew install susumutomita/tap/tenkacloud`.
2. Run `tenkacloud deploy aws` or `tenkacloud deploy cloudflare` without approval flags or a terminal. This reports missing prerequisites or stops at the plan without creating anything.
3. For each missing tool, explain why it is needed and ask before running the installation command shown. For missing sign-ins, have the person run the indicated command in their own terminal and sign in using their own browser. For Cloudflare have them set the account and token privately.
4. Repeat the check. Show the service, account, region if applicable, resources and costs. Ask whether to proceed. Also show the list of problems. If it warns that "this deployment does not have them", ask about these problems separately: only if the person agrees to lose them add `--allow-fewer-problems`. Only with that consent run the same command with `--yes`.
5. Report both public addresses and the location of the service key file. Tell them to back it up. The first organizer screen opens signed in. If the browser cannot open, pass along the command shown for the person to run in their own terminal.

## Host on this computer

With the released command installed as above, have the person run `tenkacloud` in their own terminal. They can stop it with `tenkacloud down`. Use the following steps for a source checkout.

Goal: the user runs `make local` in this checkout and signs in to the organizer console. Answer in the user's language. Go through the steps in order and report each result briefly.

### Local precautions

- Never run `make local` or `make local-reset` yourself. The organizer key is printed only to a TTY, which the Bash tool is not. Give the command, and the user runs it in their own terminal. Only `make local LOCAL_ARGS="--help"` is yours to run. Do not suggest running them with a leading `!` in the prompt either.
- Never extract a key: no pseudo-terminal such as `script`, no output redirected to a file, no search for it.
- Never ask for an organizer or team key. A pasted key is a leaked key. Organizer key: the user runs `make local-reset`, which does not change team keys. Team key: the organizer chooses **Regenerate key** for that team in the event and hands out the new one. The old one stops at once.
- Never destroy without explicit consent, after you said what will be lost: `make local-clear`, deleting events, Teardown in the console, removing Docker containers or networks, `docker system prune`, `docker network prune`. The user runs `make local-clear` themselves, without a flag that skips its question.
- Never read `.env` or other secrets.
- Never change the firewall, or ACLs and sharing of Tailscale. Show the steps only.
- Install or start tools (Rust, Docker, Tailscale) only after the user agreed to the command.

`<data-dir>`: if the user starts with `--data <data-dir>` or wants to, add it to **every** `make local`, `make down`, `make local-reset` and `make local-clear`, for example `make down LOCAL_ARGS="--data <data-dir>"`. Without it the command works on the default directory and misses the running host.

## 1. Check the machine

Read-only commands. Show the results as a table, and how to install what is missing.

- OS: macOS, Linux or WSL2. `git`, `make`.
- `cargo`, from <https://rustup.rs>. `rust/rust-toolchain.toml` selects the version. Linux also needs `cc`.
- Docker, only for Docker exercises: which one (colima, Docker Desktop, Docker Engine), `docker info --format '{{.ServerVersion}}'`, `docker compose version --short`.
- Free ports: 5174 (organizer console), 5175 (participant portal), 5200-5239 (exercise gateways). macOS: `lsof -nP -iTCP:5174-5175 -sTCP:LISTEN`, `lsof -nP -iTCP:5200-5239 -sTCP:LISTEN`.
- Ask whether a host already runs with `--data`.
- `CODESPACES=true`: skip steps 2, 4 and 5. Build, then step 6 with `make local` alone; it finds the forwarded addresses itself. Point to "GitHub Codespaces" in `docs/site/getting-started/page.mdx`.

## 2. Ask how they will host

AskUserQuestion with these four:

| Choice | Then |
| --- | --- |
| Alone on this computer | 3, then 6 with `make local`, or `make local LOCAL_ARGS="--data <data-dir>"` |
| With trusted people over LAN or Tailscale | 3, 4, 6 |
| With isolation between teams (native Linux) | 3, item 1 of 4 for the address, 5, 6 |
| In the cloud | Follow [Host in their cloud](#host-in-their-cloud) |

## 3. Build

Run `make local-build`. It fetches the problems and builds, and starts nothing. The first time takes minutes.

## 4. LAN or Tailscale

1. `<host-ip>`: `tailscale ip -4`, or this computer's private IPv4, confirmed by the user. `--lan` accepts 10.0.0.0/8, 172.16.0.0/12, 192.168.0.0/16 and 100.64.0.0/10, not `0.0.0.0`. For Tailscale, the user first checks with `tailscale version --daemon` that client and daemon are 1.104.4 or newer, and leaves Tailscale SSH and Serve off. You change nothing there. Steps: `docs/site/getting-started/page.mdx`, `id="tailscale-client-security"`; for people without Tailscale `id="tailscale-first-connection"`.

2. Say what `--unsafe-lan` means: unencrypted HTTP. Only in a trusted, separate network, never forwarded to the internet.

3. Open TCP 5175, and 5200-5239 (`--gateway-ports`) only for Docker exercises. Never 5174: the organizer uses `http://127.0.0.1:5174/` on this computer.

4. With `--lan` alone, Docker exercises are refused (`network_isolation_required`). Offer `--unsafe-docker-lan` only if all participants are trusted, and say: exercises of a team can then reach those of other teams, this computer and the LAN. It does not combine with `--competition-network`, `--vpn-peers` or public origins. An event prepared with isolation cannot start with it; create a new event.

5. Command, the second one with Docker exercises among trusted people:

   ```sh
   make local LOCAL_ARGS="--lan <host-ip> --unsafe-lan"
   ```

   ```sh
   make local LOCAL_ARGS="--lan <host-ip> --unsafe-lan --unsafe-docker-lan"
   ```

6. Participants get only `http://<host-ip>:5175/` and the key of their own team.

## 5. Isolation between teams

Native Linux only. The host refuses to start unless all of this holds. Check it with the user, change nothing:

- `docker info --format '{{json .}}'`: `ServerVersion` 28.4.x, not Docker Desktop, no rootless in `SecurityOptions`.
- `docker context inspect --format '{{.Endpoints.docker.Host}}'` is `unix:///var/run/docker.sock`, and `DOCKER_HOST` is unset or exactly that. Otherwise the user runs `unset DOCKER_HOST` first.
- `/proc/sys/net/bridge/bridge-nf-call-iptables` and `/proc/sys/net/bridge/bridge-nf-call-ip6tables` are `1`.
- The host can run `iptables`, `ip6tables` and `nsenter` as root. The user decides how.

`<pool-cidr>`: an aligned /16 to /24 inside 10.0.0.0/8, 172.16.0.0/12 or 192.168.0.0/16 that overlaps no route of `ip -j route show table all` and `ip -j -6 route show table all`. Ignore routes whose `dst` is `default`.

```sh
make local LOCAL_ARGS="--lan <host-ip> --unsafe-lan --competition-network --docker-network-pool <pool-cidr>"
```

## 6. The user starts it

1. Give the command for their own terminal, in the root of the checkout. It fetches problems and builds again, which needs the network. Right after step 3, add `--no-build` to `LOCAL_ARGS` to skip both.
2. The terminal shows once `Organizer key (shown once):`, with which the user signs in, and ends with `Next:`, what to do in the browser. Remind them not to paste the key or the link here. `--details` in `LOCAL_ARGS` adds the addresses, ports and files. In Codespaces no key is shown: the user runs `make local-reset` in a private terminal, which also ends older organizer sessions, and keeps port 5174 Private.
3. Check with `curl --fail http://127.0.0.1:5174/healthz`, with LAN also `curl --fail http://<host-ip>:5175/healthz`.
4. Creating the event, teams and keys: `docs/site/operate/run-an-event/page.mdx`.
5. To stop: `make down` in another terminal. Events stay.

## 7. Diagnose

Ask for the failing line only, never the whole terminal, with keys removed. For a message that is not here, find it with `git grep -F` and read the code that prints it. Do not guess.

| Output contains | Cause | Do |
| --- | --- | --- |
| `Another catalog operation is active.` | An interrupted run left `.tenkacloud/catalog-store/mutation.lock` | Check with `ps` that no `make local` or download runs. With consent `rmdir .tenkacloud/catalog-store/mutation.lock`, then start again |
| `Check catalog source configuration, access and validation.` | A source of problems cannot be reached, or its content is invalid | Check the network and the sources in `catalog-sources.json`. Change that file only with consent |
| `Retained unisolated Docker environments prevent remote hosting:` | Environments made without isolation are left | Trusted people only: add `--unsafe-docker-lan`. Otherwise start without `--lan`, Teardown in the console with consent, start again |
| `Remote Docker exercises require --competition-network` | `--lan` without isolation | Native Linux that meets step 5: its command. Trusted people only: item 4 of step 4. Otherwise choose again in step 2 |
| `This event was prepared with network isolation` | The host runs without isolation now | Start with the command of step 5, and the event stays usable. Only where that is impossible, create a new event |
| `Docker daemon is unavailable.`, `Docker: install or start it` | Docker or Compose is missing, or the daemon is stopped | `docker compose version` fails: install Docker with Compose. `docker info` fails: `colima start`, open Docker Desktop, or `sudo systemctl start docker`. Then restart the host; during an event agree on a time first |
| `Docker has no free network address pool.`, `The configured Docker network pool has no free compact subnets.` | No free Docker networks | Show `docker network ls`; the user decides what to remove. With isolation, choose a larger pool |
| `TenkaCloud is already running on this computer.`, `This local host already has a live owner. Use tenkacloud down first.`, `Another tenkacloud command is using` | Another host uses the same data directory | If it may stop, the user runs `make down`. Events stay |
| `Cannot listen on`, `Exercise gateway port` | Another process has the port | Show it with `lsof -nP -iTCP:<port> -sTCP:LISTEN`; the user decides. `--gateway-ports` moves the gateways |
| `LAN mode uses HTTP, not TLS.` | `--unsafe-lan` is missing | Explain item 2 of step 4, then add it |
| `--lan requires an explicit private IPv4 address of this host` | Wrong address | Item 1 of step 4 |
| `Keys are never written to redirected output.` | It was started without a TTY | The user runs `make local-reset` in their own terminal |
| `Competition networking currently supports native, rootful Linux Docker Engine 28.4.x only.`, `Both bridge netfilter families must already be enabled`, `--docker-network-pool must be an aligned private IPv4 /16 through /24 network` | A condition of step 5 is not met | Go through step 5 again; the user changes the settings |
| The console looks old after an update | The browser kept old files | Reload with Cmd+Shift+R or Ctrl+Shift+R |
