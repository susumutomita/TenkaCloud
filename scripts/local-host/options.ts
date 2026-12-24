import { isIPv4 } from "node:net";
import { resolve } from "node:path";
import { parseArgs } from "node:util";
import { consoleAppliance } from "./console-appliance";
import { DEFAULT_CONTAINER_LIMITS } from "./container-budget";
import { parseDockerNetworkPool } from "./docker-networks";
import { DEFAULT_GATEWAY_PORTS, gatewayPortsOverlap, parseGatewayPorts } from "./gateway-ports";
import { simulatorSettings } from "./simulator-hosting";

function parseHostArgs(args: string[]) {
  try {
    return parseArgs({
      args,
      strict: true,
      allowPositionals: false,
      options: {
        data: { type: "string" },
        "submission-catalog": { type: "string" },
        application: { type: "string", multiple: true },
        lan: { type: "string" },
        "unsafe-lan": { type: "boolean", default: false },
        "unsafe-docker-lan": { type: "boolean", default: false },
        "admin-port": { type: "string", default: "5174" },
        "participant-port": { type: "string" },
        "gateway-ports": { type: "string", default: DEFAULT_GATEWAY_PORTS },
        "max-active-per-team": {
          type: "string",
          default: String(DEFAULT_CONTAINER_LIMITS.perTeam),
        },
        "max-active-environments": {
          type: "string",
          default: String(DEFAULT_CONTAINER_LIMITS.global),
        },
        "container-memory-mib": {
          type: "string",
          default: String(DEFAULT_CONTAINER_LIMITS.memoryMiB),
        },
        "docker-network-pool": { type: "string" },
        "competition-network": { type: "boolean", default: false },
        "vpn-peers": { type: "string" },
        "no-build": { type: "boolean", default: false },
        "console-origin": { type: "string" },
        "web-origin-template": { type: "string" },
        "web-port": { type: "string", default: "5176" },
        "web-services": { type: "string", default: "web" },
        "public-admin-origin": { type: "string" },
        "public-participant-origin": { type: "string" },
        "behind-proxy": { type: "boolean", default: false },
        "unsafe-http": { type: "boolean", default: false },
        "aws-region": { type: "string" },
        "simulator-connections": { type: "string" },
        "simulator-endpoint": { type: "string" },
        "simulator-token-file": { type: "string" },
        "simulator-token": { type: "string" },
        "simulator-binary": { type: "string" },
        "battle-bundle": { type: "string" },
        "no-simulator": { type: "boolean", default: false },
        "update-simulator": { type: "boolean", default: false },
        "simulator-region": { type: "string" },
        "simulator-bootstrap": { type: "boolean", default: false },
        help: {
          type: "boolean",
          short: "h",
          default: false,
        },
      },
    });
  } catch (error) {
    if (args.some((arg) => arg === "--simulator-token" || arg.startsWith("--simulator-token=")))
      throw new Error(
        'Invalid local host arguments. Use make local LOCAL_ARGS="--help"; argument values were withheld.',
      );
    throw error;
  }
}

function externalSimulatorPath(
  values: ReturnType<typeof parseHostArgs>["values"],
): string | undefined {
  const connectionsPath = values["simulator-connections"];
  if (
    connectionsPath !== undefined &&
    (!connectionsPath.trim() ||
      Object.entries(values).some(
        ([key, value]) =>
          key !== "simulator-connections" &&
          (key.startsWith("simulator-") ||
            key === "no-simulator" ||
            key === "update-simulator" ||
            key === "battle-bundle") &&
          value !== false,
      ))
  )
    throw new Error("--simulator-connections is an exclusive external connection mode.");
  return connectionsPath;
}

function externalSimulatorOption(path?: string): { simulatorConnectionsPath?: string } {
  return path ? { simulatorConnectionsPath: resolve(path) } : {};
}

function localSimulatorListener(hostname: string, exposed: boolean, vpn?: string): boolean {
  return hostname === "127.0.0.1" && !exposed && !vpn;
}

function isExplicitSimulator(
  simulator: ReturnType<typeof simulatorSettings>,
  path?: string,
): boolean {
  return Boolean(simulator ?? path);
}

export function parseOptions(
  args: string[],
  repositoryRoot: string,
  environment: Readonly<Record<string, string | undefined>> = process.env,
) {
  const { values } = parseHostArgs(args);
  const port = (raw: string): number => {
    if (!/^\d+$/u.test(raw) || Number(raw) < 1024 || Number(raw) > 65535)
      throw new Error("Ports must be integers from 1024 to 65535.");
    return Number(raw);
  };
  const adminPort = port(values["admin-port"]);
  const participantPort = port(values["participant-port"] ?? "5175");
  const appliance = consoleAppliance(values);
  const exposure = appliance
    ? undefined
    : publicExposure({
        ...values,
        ...codespacesOrigins(values, environment, adminPort, participantPort),
      });
  assertUnsafeDockerLan(values, Boolean(exposure));
  assertExposureEnvironment(Boolean(appliance), exposure, values.lan, environment);
  assertCompetitionOptions(
    values["competition-network"],
    values["docker-network-pool"],
    Boolean(exposure),
  );
  assertVpnOptions(values, Boolean(exposure));
  const hostname = exposure ? "0.0.0.0" : listenAddress(values.lan, values["unsafe-lan"]);
  const gatewayPorts = parseGatewayPorts(values["gateway-ports"]);
  // With --vpn-peers the registration supplies the participant port; vpnListener checks it.
  assertListenerPorts(
    adminPort,
    values["vpn-peers"] ? undefined : participantPort,
    gatewayPorts,
    appliance?.webPort,
  );
  if (values["aws-region"] !== undefined)
    throw new Error(
      "AWS problems require cloud hosting. --aws-region is no longer accepted by make local; use the reviewed make deploy workflow when cloud hosting is ready.",
    );
  const connectionsPath = externalSimulatorPath(values);
  const simulator = simulatorSettings(values);
  const explicitSimulator = isExplicitSimulator(simulator, connectionsPath);
  assertSimulatorOptions(values, explicitSimulator, hostname, Boolean(exposure || appliance));
  const loopback = localSimulatorListener(
    hostname,
    Boolean(exposure ?? appliance),
    values["vpn-peers"],
  );
  const managedSimulator = managedSimulatorOptions(values, explicitSimulator, loopback);
  return {
    ...applicationOption(values, loopback),
    ...externalSimulatorOption(connectionsPath),
    ...(simulator ? { simulator } : {}),
    ...(managedSimulator ? { managedSimulator } : {}),
    dataDirectory: resolve(values.data ?? joinDefault(repositoryRoot)),
    competitionNetwork: values["competition-network"],
    unsafeDockerLan: values["unsafe-docker-lan"],
    ...(values["vpn-peers"] ? { vpnPeerPath: resolve(values["vpn-peers"]) } : {}),
    ...(values["submission-catalog"]
      ? { submissionCatalogPath: resolve(values["submission-catalog"]) }
      : {}),
    containerLimits: {
      perTeam: positiveLimit(values["max-active-per-team"], 40),
      global: positiveLimit(values["max-active-environments"], 40),
      memoryMiB: positiveLimit(values["container-memory-mib"], 1024 * 1024),
    },
    ...(values["docker-network-pool"]
      ? { dockerNetworkPool: parseDockerNetworkPool(values["docker-network-pool"]) }
      : {}),
    hostname,
    ...(appliance ? { consoleAppliance: appliance } : {}),
    adminPort,
    participantPort,
    gatewayPorts,
    ...(exposure ? { public: exposure } : {}),
    build: !values["no-build"],
    help: values.help,
  };
}

/** Naming a directory is the organizer's decision to run its start command on this machine. */
function applicationOption(
  values: {
    application?: readonly string[];
    "behind-proxy"?: boolean;
    "competition-network"?: boolean;
  },
  loopback: boolean,
): { applicationPaths?: readonly string[] } {
  const paths = values.application;
  if (!paths) return {};
  const sameMachine = loopback && !values["behind-proxy"] && !values["competition-network"];
  if (!sameMachine || paths.some((path) => !path.trim()))
    throw new Error(
      "--application names an application or problem directory for same-machine hosting only; it cannot be combined with LAN, VPN, public or isolated-network hosting.",
    );
  return { applicationPaths: paths.map((path) => resolve(path)) };
}

/** The Battle bundle is used only by a Simulator this host starts on the same machine. */
function battleBundleOption(
  bundle: string | undefined,
  sameMachineManaged: boolean,
): { battleBundle?: string } {
  if (bundle === undefined) return {};
  if (!bundle.trim() || !sameMachineManaged)
    throw new Error(
      "--battle-bundle names a bundle directory for automatic same-machine Simulator startup only.",
    );
  return { battleBundle: resolve(bundle) };
}

function managedSimulatorOptions(
  values: {
    "simulator-binary"?: string;
    "battle-bundle"?: string;
    "no-simulator"?: boolean;
    "behind-proxy"?: boolean;
    "update-simulator"?: boolean;
  },
  explicitSimulator: boolean,
  loopback: boolean,
): { binary?: string; update?: boolean; battleBundle?: string } | undefined {
  const sameMachineManaged =
    !explicitSimulator && !values["no-simulator"] && loopback && !values["behind-proxy"];
  const battle = battleBundleOption(values["battle-bundle"], sameMachineManaged);
  if (
    values["update-simulator"] &&
    (values["no-simulator"] ||
      values["simulator-binary"] !== undefined ||
      explicitSimulator ||
      !loopback ||
      values["behind-proxy"])
  )
    throw new Error(
      "--update-simulator is only for automatic same-machine Simulator startup, without --no-simulator or an explicit connection/binary.",
    );
  if (values["no-simulator"] && (explicitSimulator || values["simulator-binary"] !== undefined))
    throw new Error(
      "--no-simulator cannot be combined with simulator connection or binary options.",
    );
  if (values["simulator-binary"] !== undefined && (explicitSimulator || !loopback))
    throw new Error("--simulator-binary is only for automatic same-machine simulator startup.");
  if (!sameMachineManaged) return undefined;
  const binary = values["simulator-binary"];
  if (binary !== undefined && !binary.trim())
    throw new Error("--simulator-binary must name an existing executable.");
  if (binary) return { binary: resolve(binary), ...battle };
  return values["update-simulator"] ? { update: true, ...battle } : battle;
}

function assertSimulatorOptions(
  values: { "simulator-bootstrap"?: boolean; "vpn-peers"?: string; "behind-proxy"?: boolean },
  simulator: ReturnType<typeof simulatorSettings> | boolean,
  hostname: string,
  publicSurface: boolean,
): void {
  if (values["simulator-bootstrap"] && !simulator)
    throw new Error("--simulator-bootstrap requires the explicit simulator connection options.");
  if (
    simulator &&
    (hostname !== "127.0.0.1" || publicSurface || values["vpn-peers"] || values["behind-proxy"])
  )
    throw new Error(
      "Simulator hosting currently supports same-machine loopback participants only; LAN, VPN, public/proxy and console-appliance exposure are not supported.",
    );
}

/** Select exact forwarded origins; this neither opens ports nor changes their visibility. */
function codespacesOrigins(
  values: {
    lan?: string;
    "vpn-peers"?: string;
    "public-admin-origin"?: string;
    "public-participant-origin"?: string;
  },
  environment: Readonly<Record<string, string | undefined>>,
  adminPort: number,
  participantPort: number,
): { "public-admin-origin"?: string; "public-participant-origin"?: string } {
  if (
    environment.CODESPACES !== "true" ||
    values.lan !== undefined ||
    values["vpn-peers"] !== undefined ||
    values["public-admin-origin"] !== undefined ||
    values["public-participant-origin"] !== undefined
  )
    return {};
  const name = environment.CODESPACE_NAME ?? "";
  const domain = environment.GITHUB_CODESPACES_PORT_FORWARDING_DOMAIN;
  if (
    !/^[a-z0-9](?:[a-z0-9-]*[a-z0-9])?$/u.test(name) ||
    `${name}-${adminPort}`.length > 63 ||
    `${name}-${participantPort}`.length > 63 ||
    domain !== "app.github.dev"
  )
    throw new Error(
      "Invalid Codespaces name or forwarding domain; use valid Codespaces metadata or explicit public origins.",
    );
  return {
    "public-admin-origin": `https://${name}-${adminPort}.${domain}`,
    "public-participant-origin": `https://${name}-${participantPort}.${domain}`,
  };
}

/** Dropping team network isolation is only for a trusted group on an explicit LAN listener. */
function assertUnsafeDockerLan(
  values: {
    "unsafe-docker-lan"?: boolean;
    "unsafe-lan"?: boolean;
    "competition-network"?: boolean;
    "vpn-peers"?: string;
    lan?: string;
  },
  exposed: boolean,
): void {
  if (!values["unsafe-docker-lan"]) return;
  if (!values.lan || !values["unsafe-lan"])
    throw new Error("--unsafe-docker-lan requires --lan <private-ip> --unsafe-lan.");
  if (values["competition-network"] || values["vpn-peers"] || exposed)
    throw new Error(
      "--unsafe-docker-lan drops team network isolation; it cannot be combined with --competition-network, --vpn-peers, or public origins.",
    );
}

function assertVpnOptions(
  values: {
    "vpn-peers"?: string;
    "competition-network"?: boolean;
    lan?: string;
    "participant-port"?: string;
  },
  publicExposure: boolean,
): void {
  if (values["vpn-peers"] && (!values["competition-network"] || values.lan || publicExposure))
    throw new Error(
      "--vpn-peers requires --competition-network and dedicated VPN listeners; LAN/public modes cannot be combined.",
    );
  if (values["vpn-peers"] && values["participant-port"] !== undefined)
    throw new Error(
      "--vpn-peers takes the participant port from the VPN registration; omit --participant-port.",
    );
}

function assertListenerPorts(
  adminPort: number,
  participantPort: number | undefined,
  gatewayPorts: ReturnType<typeof parseGatewayPorts>,
  webPort: number | undefined,
): void {
  if (adminPort === participantPort)
    throw new Error("Use different ports for the host console and participant portal.");
  if (participantPort !== undefined)
    assertWebPort(webPort, adminPort, participantPort, gatewayPorts);
  if (
    gatewayPortsOverlap(gatewayPorts, adminPort) ||
    (participantPort !== undefined && gatewayPortsOverlap(gatewayPorts, participantPort))
  )
    throw new Error(
      "--gateway-ports must not include the host console or participant portal port.",
    );
}

/** The root-owned VPN registration owns the participant listener address and port. */
export function vpnListener(
  options: ReturnType<typeof parseOptions>,
  plan: { readonly serverIpv4: string; readonly participantPort: number },
): { hostname: string; participantPort: number } {
  assertListenerPorts(
    options.adminPort,
    plan.participantPort,
    options.gatewayPorts,
    options.consoleAppliance?.webPort,
  );
  return { hostname: plan.serverIpv4, participantPort: plan.participantPort };
}

/** Served through a TLS-terminating proxy; both listeners bind every interface of the container. */
export interface PublicExposure {
  /** The origins the proxy serves. Host and Origin checks compare requests against them. */
  readonly adminOrigin: string;
  readonly participantOrigin: string;
  /** Key the invalid-credential limiter on the entry the trusted proxy appended to X-Forwarded-For. */
  readonly behindProxy: boolean;
}

function publicExposure(values: {
  "public-admin-origin"?: string;
  "public-participant-origin"?: string;
  "behind-proxy"?: boolean;
  "unsafe-http"?: boolean;
}): PublicExposure | undefined {
  const admin = values["public-admin-origin"];
  const participant = values["public-participant-origin"];
  if (!admin && !participant) {
    if (values["behind-proxy"] || values["unsafe-http"])
      throw new Error("--behind-proxy and --unsafe-http need the public origins.");
    return undefined;
  }
  if (!admin || !participant)
    throw new Error("Give both --public-admin-origin and --public-participant-origin.");
  const adminOrigin = publicOrigin(admin, values["unsafe-http"] ?? false);
  const participantOrigin = publicOrigin(participant, values["unsafe-http"] ?? false);
  if (adminOrigin === participantOrigin)
    throw new Error("The host console and participant portal need different origins.");
  return { adminOrigin, participantOrigin, behindProxy: values["behind-proxy"] ?? false };
}

function publicOrigin(raw: string, unsafeHttp: boolean): string {
  let url: URL;
  try {
    url = new URL(raw);
  } catch {
    throw new Error(`${raw} is not a URL.`);
  }
  if (url.origin !== raw.replace(/\/$/u, ""))
    throw new Error(`${raw} must be an origin only: scheme, host and optional port.`);
  if (url.protocol === "http:" && !unsafeHttp)
    throw new Error(
      `${raw} uses HTTP. Public hosting needs HTTPS at the proxy; --unsafe-http is for local tests only.`,
    );
  if (url.protocol !== "https:" && url.protocol !== "http:")
    throw new Error(`${raw} must use https.`);
  return url.origin;
}

/** Loopback by default; bind one acknowledged private or shared-address IPv4. */
function listenAddress(lan: string | undefined, unsafeLan: boolean): string {
  if (!lan) {
    if (unsafeLan) throw new Error("--unsafe-lan requires --lan <private-ip>.");
    return "127.0.0.1";
  }
  const parts = lan.split(".").map(Number);
  const privateAddress =
    parts[0] === 10 ||
    (parts[0] === 172 && (parts[1] ?? 0) >= 16 && (parts[1] ?? 0) <= 31) ||
    (parts[0] === 192 && parts[1] === 168) ||
    (parts[0] === 100 && (parts[1] ?? 0) >= 64 && (parts[1] ?? 0) <= 127);
  if (!isIPv4(lan) || !privateAddress)
    throw new Error("--lan requires an explicit private IPv4 address of this host, not 0.0.0.0.");
  if (!unsafeLan)
    throw new Error(
      "LAN mode uses HTTP, not TLS. Add --unsafe-lan only on a trusted isolated network.",
    );
  return lan;
}

function joinDefault(root: string): string {
  return resolve(root, ".tenkacloud/host");
}

function positiveLimit(raw: string, maximum: number): number {
  if (!/^\d+$/u.test(raw) || Number(raw) < 1 || Number(raw) > maximum)
    throw new Error(`Resource limit must be an integer from 1 to ${maximum}.`);
  return Number(raw);
}

function assertCompetitionOptions(
  enabled: boolean,
  pool: string | undefined,
  exposed: boolean,
): void {
  if (enabled && (!pool || exposed))
    throw new Error(
      "--competition-network requires --docker-network-pool and local native hosting, not public origins.",
    );
}

function assertExposureEnvironment(
  appliance: boolean,
  exposure: PublicExposure | undefined,
  lan: string | undefined,
  environment: Readonly<Record<string, string | undefined>>,
): void {
  // Inside the hosted image loopback is unreachable and the log would carry the host key.
  if (appliance && environment.TENKACLOUD_HOST_REQUIRE_PUBLIC === "1")
    throw new Error("Console appliance requires native Linux hosting, not the hosted image.");
  if (!exposure && environment.TENKACLOUD_HOST_REQUIRE_PUBLIC === "1")
    throw new Error(
      "This image runs behind a TLS proxy. Pass --public-admin-origin and --public-participant-origin.",
    );
  if (exposure && lan) throw new Error("Choose either --lan or the public origins, not both.");
}

function assertWebPort(
  webPort: number | undefined,
  adminPort: number,
  participantPort: number,
  gatewayPorts: ReturnType<typeof parseGatewayPorts>,
): void {
  if (
    webPort !== undefined &&
    ([adminPort, participantPort].includes(webPort) || gatewayPortsOverlap(gatewayPorts, webPort))
  )
    throw new Error("Web broker port must not overlap host listeners or gateway slots.");
}
