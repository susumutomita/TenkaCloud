import {
  CreateStackCommand,
  type CreateStackCommandInput,
  DeleteStackCommand,
  DescribeStackEventsCommand,
  DescribeStacksCommand,
  type Tag,
} from "@aws-sdk/client-cloudformation";
import {
  AssumeRoleCommand,
  type AssumeRoleCommandInput,
  GetCallerIdentityCommand,
} from "@aws-sdk/client-sts";
import type { CredentialsProvider } from "../cloudformation-engine";
import { SIMULATOR_ACCOUNT } from "../simulator-bootstrap";

export const OPERATOR_ACCOUNT = "999999999999";
export const SIMULATOR_ENDPOINT = "http://127.0.0.1:4566";

/** For hosts under test that must not run a disruption command. */
export function noSsm(): never {
  throw new Error("unexpected SSM client");
}

interface FakeStack {
  stackId: string;
  name: string;
  status: string;
  tags: Tag[];
  reason?: string;
}

/** The flag a fake stack reports: unique per stack, so one team's flag never fits another's. */
export function fakeFlag(stackName: string): string {
  return `TC{${stackName}}`;
}

function fakeFlagOutput(stackName: string): string {
  if (stackName.includes("lambda-settings-viewer")) return "ReleaseTokenValue";
  return stackName.includes("kintone-aruaru") ? "SmileCode" : "ParameterValue";
}

/** The parameter name a fake stack reports, which its participants may see. */
export function fakeParameter(stackName: string): string {
  return `/${stackName}/hello`;
}

/** STS and CloudFormation as they behave for these calls; each poll moves a stack one step. */
export class FakeAws {
  readonly assumed: AssumeRoleCommandInput[] = [];
  readonly created: CreateStackCommandInput[] = [];
  readonly deleted: string[] = [];
  readonly stacks: FakeStack[] = [];
  createOutcome: "complete" | "rollback" | "lost-response" = "complete";
  beforeCreate?: (input: CreateStackCommandInput) => void;
  /** A template whose stack completes without the flag output, or with a blank one. */
  flagOutput: "flag" | "missing" | "blank" = "flag";
  identityCalls = 0;
  /** The API Gateway address a stack with a page reports. */
  pageAddress = "https://0123456789.execute-api.ap-northeast-1.amazonaws.com/play/";

  readonly sts = {
    send: async (command: unknown) => {
      if (command instanceof GetCallerIdentityCommand) {
        this.identityCalls += 1;
        return { Account: OPERATOR_ACCOUNT };
      }
      if (!(command instanceof AssumeRoleCommand)) throw new Error("unexpected STS call");
      this.assumed.push(command.input);
      return {
        Credentials: {
          AccessKeyId: "AKIA",
          SecretAccessKey: "secret",
          SessionToken: "token",
          Expiration: new Date(Date.now() + 900_000),
        },
      };
    },
  };

  readonly cloudFormation = (credentials: CredentialsProvider) => ({
    send: async (command: unknown) => {
      await credentials();
      if (command instanceof CreateStackCommand) return this.create(command.input);
      if (command instanceof DescribeStacksCommand)
        return this.describe(String(command.input.StackName));
      if (command instanceof DescribeStackEventsCommand) {
        const stack = this.find(String(command.input.StackName));
        return {
          StackEvents: stack
            ? [
                {
                  StackId: stack.stackId,
                  EventId: `${stack.stackId}-${stack.status}`,
                  Timestamp: new Date("2026-01-01T00:00:00Z"),
                  LogicalResourceId: stack.name,
                  ResourceType: "AWS::CloudFormation::Stack",
                  ResourceStatus: stack.status,
                },
              ]
            : [],
        };
      }
      if (command instanceof DeleteStackCommand) {
        const stack = this.find(String(command.input.StackName));
        if (stack) {
          this.deleted.push(stack.stackId);
          stack.status = "DELETE_IN_PROGRESS";
        }
        return {};
      }
      throw new Error("unexpected CloudFormation call");
    },
  });

  private create(input: CreateStackCommandInput) {
    this.created.push(input);
    this.beforeCreate?.(input);
    const name = String(input.StackName);
    if (this.find(name)) throw new Error(`Stack ${name} already exists`);
    const stack = this.seedStack(name, input.Tags ?? []);
    stack.status = "CREATE_IN_PROGRESS";
    if (this.createOutcome === "lost-response") throw new Error("socket hang up");
    return { StackId: stack.stackId };
  }

  seedStack(name: string, tags: Tag[] = []): FakeStack {
    const accountId =
      /^arn:aws:iam::(\d{12}):role\//u.exec(this.assumed.at(-1)?.RoleArn ?? "")?.[1] ??
      SIMULATOR_ACCOUNT;
    const stack: FakeStack = {
      stackId: `arn:aws:cloudformation:ap-northeast-1:${accountId}:stack/${name}/${this.stacks.length}`,
      name,
      status: "CREATE_COMPLETE",
      tags,
    };
    this.stacks.push(stack);
    return stack;
  }

  private find(nameOrId: string): FakeStack | undefined {
    return this.stacks.find(
      (stack) =>
        stack.stackId === nameOrId ||
        (stack.name === nameOrId && stack.status !== "DELETE_COMPLETE"),
    );
  }

  private describe(nameOrId: string) {
    const stack = this.find(nameOrId);
    if (!stack) throw new Error(`Stack with id ${nameOrId} does not exist`);
    if (stack.status === "CREATE_IN_PROGRESS") {
      stack.status = this.createOutcome === "rollback" ? "ROLLBACK_COMPLETE" : "CREATE_COMPLETE";
      if (this.createOutcome === "rollback") stack.reason = "The following resource(s) failed";
    } else if (stack.status === "DELETE_IN_PROGRESS") stack.status = "DELETE_COMPLETE";
    return {
      Stacks: [
        {
          StackId: stack.stackId,
          StackName: stack.name,
          StackStatus: stack.status,
          StackStatusReason: stack.reason,
          Tags: stack.tags,
          Outputs: [
            ...(this.flagOutput === "missing"
              ? []
              : [
                  {
                    // Each reviewed flag problem names its own flag output.
                    OutputKey: fakeFlagOutput(stack.name),
                    OutputValue: this.flagOutput === "blank" ? " " : fakeFlag(stack.name),
                  },
                ]),
            { OutputKey: "ParameterName", OutputValue: fakeParameter(stack.name) },
            { OutputKey: "ParameterConsoleUrl", OutputValue: "https://console.example/p" },
            ...(stack.name.includes("kintone-aruaru")
              ? [{ OutputKey: "PlayUrl", OutputValue: this.pageAddress }]
              : []),
            ...(stack.name.includes("hello-world-battle")
              ? [
                  { OutputKey: "FrontendUrl", OutputValue: "" },
                  { OutputKey: "ApiUrl", OutputValue: "" },
                  { OutputKey: "Ec2HostHint", OutputValue: "ec2-203-0-113-10.example.com" },
                  { OutputKey: "InstanceId", OutputValue: "i-0123456789abcdef0" },
                ]
              : []),
          ],
        },
      ],
    };
  }
}
