import { existsSync, readFileSync } from "node:fs";
import { Agent } from "node:https";
import { join } from "node:path";
import {
  CloudFormationClient,
  DescribeStackEventsCommand,
  DescribeStacksCommand,
  type Stack,
  type StackEvent,
} from "@aws-sdk/client-cloudformation";
import { assertSimulatorProxyDisabled } from "../simulator-hosting";

/** Requests that run at the same time, so an application with many stacks stays quick to read. */
const PARALLEL = 8;

export interface ApplicationStack {
  readonly name: string;
  readonly id: string;
  readonly region: string;
  readonly status: string;
  readonly outputs: Readonly<Record<string, string>>;
}

/** What a simulator writes for the AWS SDKs of the application that it serves. */
interface SdkSettings {
  readonly endpoint: string;
  readonly region: string;
  readonly credentials: { readonly accessKeyId: string; readonly secretAccessKey: string };
  readonly ca: string;
}

function setting(text: string, name: string): string | undefined {
  return new RegExp(`^\\s*${name}\\s*=\\s*(\\S+)\\s*$`, "mu").exec(text)?.[1];
}

/** Undefined until the simulator has written every file, which it does while it starts. */
function sdkSettings(directory: string): SdkSettings | undefined {
  const paths = ["endpoint", "config", "emulator_credentials", "ca.pem"].map((name) =>
    join(directory, name),
  );
  if (!paths.every((path) => existsSync(path))) return undefined;
  const [address = "", config = "", secrets = "", ca = ""] = paths.map((path) =>
    readFileSync(path, "utf8"),
  );
  const accessKeyId = setting(secrets, "aws_access_key_id");
  const secretAccessKey = setting(secrets, "aws_secret_access_key");
  if (!address.trim() || !accessKeyId || !secretAccessKey) return undefined;
  const endpoint = new URL(address.trim());
  if (endpoint.protocol !== "https:" || endpoint.hostname !== "127.0.0.1")
    throw new Error("The application's simulator must listen on https://127.0.0.1.");
  return {
    endpoint: endpoint.origin,
    region: setting(config, "region") ?? "us-east-1",
    credentials: { accessKeyId, secretAccessKey },
    ca,
  };
}

/** The variables that lead an AWS SDK or the AWS CLI to the application's simulator. */
export function sdkEnvironment(directory: string): Record<string, string> {
  return {
    AWS_CONFIG_FILE: join(directory, "config"),
    AWS_SHARED_CREDENTIALS_FILE: join(directory, "emulator_credentials"),
    AWS_CA_BUNDLE: join(directory, "ca.pem"),
    NODE_EXTRA_CA_CERTS: join(directory, "ca.pem"),
  };
}

async function inParallel<Item, Result>(
  items: readonly Item[],
  work: (item: Item) => Promise<Result>,
): Promise<Result[]> {
  const results: Result[] = [];
  for (let start = 0; start < items.length; start += PARALLEL)
    results.push(...(await Promise.all(items.slice(start, start + PARALLEL).map(work))));
  return results;
}

function stackOf(stack: Stack, region: string): ApplicationStack[] {
  const { StackName: name, StackId: id, StackStatus: status } = stack;
  if (!name || !id || !status || status === "DELETE_COMPLETE") return [];
  const outputs = (stack.Outputs ?? []).flatMap(({ OutputKey, OutputValue }) =>
    OutputKey && OutputValue !== undefined ? [[OutputKey, OutputValue] as const] : [],
  );
  return [{ name, id, region, status, outputs: Object.fromEntries(outputs) }];
}

/** Reads the stacks that an application deployed into its own simulator, however many. */
export class ApplicationStacks {
  private constructor(private readonly settings: SdkSettings) {}

  static open(directory: string): ApplicationStacks | undefined {
    const settings = sdkSettings(directory);
    return settings && new ApplicationStacks(settings);
  }

  private async with<Result>(
    region: string,
    work: (client: CloudFormationClient) => Promise<Result>,
  ): Promise<Result> {
    assertSimulatorProxyDisabled();
    const { endpoint, credentials, ca } = this.settings;
    const client = new CloudFormationClient({
      endpoint,
      credentials,
      region,
      maxAttempts: 2,
      requestHandler: {
        httpsAgent: new Agent({ ca }),
        connectionTimeout: 5_000,
        requestTimeout: 20_000,
      },
    });
    try {
      return await work(client);
    } finally {
      client.destroy();
    }
  }

  /** Every stack in the simulator's own region and in `regions`; deleted ones are left out. */
  async list(regions: Iterable<string> = []): Promise<readonly ApplicationStack[]> {
    const all = [...new Set([this.settings.region, ...regions])];
    const found = await inParallel(all, (region) => this.inRegion(region));
    return [...new Map(found.flat().map((stack) => [stack.id, stack])).values()].sort(
      (left, right) => left.name.localeCompare(right.name),
    );
  }

  private inRegion(region: string): Promise<ApplicationStack[]> {
    return this.with(region, async (client) => {
      const stacks: ApplicationStack[] = [];
      let page: string | undefined;
      do {
        const response = await client.send(new DescribeStacksCommand({ NextToken: page }));
        stacks.push(...(response.Stacks ?? []).flatMap((stack) => stackOf(stack, region)));
        page = response.NextToken;
      } while (page);
      return stacks;
    });
  }

  /** The events of all these stacks, newest first as CloudFormation returns them. */
  async events(stacks: readonly ApplicationStack[]): Promise<readonly StackEvent[]> {
    const found = await inParallel(stacks, (stack) =>
      this.with(stack.region, async (client) => {
        const events: StackEvent[] = [];
        let page: string | undefined;
        do {
          const response = await client.send(
            new DescribeStackEventsCommand({ StackName: stack.id, NextToken: page }),
          );
          events.push(...(response.StackEvents ?? []));
          page = response.NextToken;
        } while (page);
        return events;
      }),
    );
    return found
      .flat()
      .sort((left, right) => (right.Timestamp?.getTime() ?? 0) - (left.Timestamp?.getTime() ?? 0));
  }
}

/** Deployed and usable, as CloudFormation itself defines it. */
export function deployed(stack: ApplicationStack): boolean {
  return /^(?:CREATE|UPDATE|IMPORT)_COMPLETE$/u.test(stack.status);
}

/** A state that only a new deployment leaves. */
export function failed(stack: ApplicationStack): boolean {
  return /(?:_FAILED|ROLLBACK_COMPLETE)$/u.test(stack.status);
}
