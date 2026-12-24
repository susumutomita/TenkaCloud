import { CfnOutput } from "aws-cdk-lib";
import type { IProject } from "aws-cdk-lib/aws-codebuild";
import type { Table } from "aws-cdk-lib/aws-dynamodb";
import type { IFunction } from "aws-cdk-lib/aws-lambda";
import type { NodejsFunction } from "aws-cdk-lib/aws-lambda-nodejs";
import type { ILogGroup } from "aws-cdk-lib/aws-logs";
import type { IBucket } from "aws-cdk-lib/aws-s3";
import type { Construct } from "constructs";
import { CoordinationArtifactBucket } from "./coordination-artifact-bucket.js";
import { CoordinationDispatcherLambda } from "./coordination-dispatcher-lambda.js";
import { CoordinationPluginBundle } from "./coordination-plugin-bundle.js";
import {
  DEFAULT_DEV_MOCK_RUNTIME_CONFIG,
  ParticipantPortalHosting,
  type ParticipantPortalRuntimeConfig,
} from "./participant-portal-hosting.js";
import { ParticipantPortalLambda } from "./participant-portal-lambda.js";
import { createPortalSessionSecret } from "./portal-session-secret.js";

export interface BuildParticipantPortalSubsystemArgs {
  readonly mcpOAuth?: import("./mcp-oauth-config.js").McpOAuthConfig;
  readonly executionArtifactBucket?: IBucket;
  /**
   * [Issue #2441 / Phase B PR-6] `controlDataBackend` が純 SQL (`turso`) のとき
   * `ProblemDeployBackendStack` は本 table を synth しない (= `undefined`)。
   */
  readonly deploymentsTable?: Table;
  /**
   * [Issue #2440] `controlDataBackend` が純 SQL (`turso`) のとき
   * `ProblemDeployBackendStack` は本 table を synth しない (= `undefined`)。
   */
  readonly eventsTable?: Table;
  /**
   * [Issue #2442 / Phase C1] `controlDataBackend` が純 SQL (`turso`) のとき
   * `ProblemDeployBackendStack` は本 table を synth しない (= `undefined`)。
   */
  readonly endpointsTable?: Table;
  readonly problemsScoring: Readonly<Record<string, unknown>>;
  readonly problemsWriteups: Readonly<Record<string, unknown>>;
  readonly problemsEndpoints: Readonly<Record<string, unknown>>;
  readonly problemsCoordination: Readonly<Record<string, unknown>>;
  readonly problemsCoordinationBundles: Readonly<Record<string, string>>;
  readonly environmentName: string;
  readonly runtimeConfig: ParticipantPortalRuntimeConfig | "default-dev-mock";
  readonly region: string;
  /**
   * Deploy CodeBuild `Project`。`GET /portal/me/deploy-logs` が競技者の deploy build ログを
   * stream するのに、 portal Lambda role へ この project の build + log group への read-only を
   * least-privilege で付与するために渡す (`ParticipantPortalLambda` が grant を組み立てる)。
   */
  readonly deployCodeBuildProject?: IProject;
  /**
   * Issue #2291: Lambda 経路 (`deployViaLambda` ON) の deploy 進捗を書く jobId stream の log group。
   * present のときだけ portal Lambda に `logs:GetLogEvents` read scope + `DEPLOY_JOB_LOG_GROUP` env を
   * 付与する。 未指定 (= CodeBuild 経路 / flag OFF) では追加 grant/env なし (= synth byte 互換)。
   */
  readonly deployJobLogGroup?: ILogGroup;
  /**
   * control-plane data backend。 `ParticipantPortalLambda` と `CoordinationDispatcherLambda` の
   * 両方へ渡す。
   *
   * 以前ここには「dispatcher は最小 IAM を維持するため Turso env/IAM を持たせない」と書いてあった。
   * それは DynamoDB しか無かった頃は成立していたが、純 SQL profile では table 自体を synth しない
   * ので、dispatcher は table 名も Turso 設定も持たない Lambda になり、`resolveDeploymentsRepository`
   * が dynamodb 分岐へ落ちて毎 request throw していた。coordination plugin を使う battle が
   * まるごと遊べなくなるので、この「最小 IAM」は成立しない (Issue 486)。SSM read は
   * `tursoAuthTokenParameterName` があるときだけ付くため、DynamoDB profile の IAM は不変。
   */
  readonly controlDataBackend?: string;
  /** Public remote libSQL URL. Never contains authentication material. */
  readonly tursoDatabaseUrl?: string;
  /** SSM SecureString parameter name containing the libSQL auth token. */
  readonly tursoAuthTokenParameterName?: string;
}

export interface ParticipantPortalSubsystemOutputs {
  /**
   * [Issue #3152] The artifact bucket, when one was created.
   *
   * Returned so the event and deploy API Lambdas — which own teardown and must
   * remove a torn-down scope's objects — can be granted access to it. They are
   * built before this subsystem, so the grant is wired by the caller.
   */
  readonly coordinationArtifactBucket?: IBucket;
  readonly participantPortalLambda: IFunction;
  readonly participantPortalUrl: string;
  /**
   * [#2324] scoring-driven coordination tick の実行先。 採点 Lambda が per-minute pass で
   * tick 対象を集めて本 Lambda を async Invoke し、 plugin の runTick を最小 IAM の dispatcher 内で走らせる
   * (資格情報分離)。 caller が `grantInvoke` + function name env を配線するため公開する。
   *
   * [Issue #3151] 具体型 (`NodejsFunction`) で返す。 caller は grantInvoke と function name に
   * 加えて **log group** を要る -- coordination state のサイズ予算警告を metric filter で
   * 拾うのがこの Lambda の log だけであり、 `IFunction` はそれを公開しない。
   */
  readonly coordinationDispatcherLambda: NodejsFunction;
}

/**
 * Issue #2220: extracted verbatim from `ProblemDeployBackendStack`'s constructor (formerly
 * lines 511-572, guarded by `if (props.participantPortal)`) to shrink the constructor. `scope`
 * MUST be the stack instance itself (all construct IDs below are unprefixed, exactly as they
 * were inline) — moving this to a nested construct would change every logical ID beneath it
 * (data-loss-class REPLACE on the portal Lambda / CloudFront distribution). Caller decides
 * whether to call this at all (mirrors the original `if (props.participantPortal)` guard).
 *
 * Issue #1420: inter-team coordination dispatch を participant-portal Lambda
 * (sts:AssumeRole / ssm / kms 保持) から分離し、 coordination state 行しか触れない最小 IAM の
 * 専用 Lambda で動かす。 未信頼の問題同梱 plugin を in-process 実行しても competitor 資格情報・
 * 他テナントデータに到達できない。
 * coordination plugin を宣言した問題があれば、synth-bundle 済み .mjs を専用 S3 bucket に
 * 配置し、dispatcher が runtime に download して dynamic import する。0 件なら bucket は作らない。
 */
export function buildParticipantPortalSubsystem(
  scope: Construct,
  args: BuildParticipantPortalSubsystemArgs,
): ParticipantPortalSubsystemOutputs {
  const portalSessionSecret = createPortalSessionSecret(scope);
  const portalLambda = new ParticipantPortalLambda(scope, "ParticipantPortalLambda", {
    portalSessionSecret,
    mcpOAuth: args.mcpOAuth,
    deploymentsTable: args.deploymentsTable,
    eventsTable: args.eventsTable,
    endpointsTable: args.endpointsTable,
    problemsScoring: args.problemsScoring,
    problemsWriteups: args.problemsWriteups,
    problemsEndpoints: args.problemsEndpoints,
    problemsCoordination: args.problemsCoordination,
    environmentName: args.environmentName,
    ...(args.deployCodeBuildProject ? { deployCodeBuildProject: args.deployCodeBuildProject } : {}),
    // #2291: only when the Lambda deploy path is on (flag OFF → absent, no extra grant/env).
    ...(args.deployJobLogGroup ? { deployJobLogGroup: args.deployJobLogGroup } : {}),
    // Issue #2440: control-plane data backend (default dynamodb は env を足さず byte 互換)。
    controlDataBackend: args.controlDataBackend,
    ...(args.tursoDatabaseUrl ? { tursoDatabaseUrl: args.tursoDatabaseUrl } : {}),
    ...(args.tursoAuthTokenParameterName
      ? { tursoAuthTokenParameterName: args.tursoAuthTokenParameterName }
      : {}),
  });
  new CfnOutput(scope, "ParticipantPortalApiUrl", {
    value: portalLambda.url.url,
    description:
      "Participant Portal Lambda Function URL (session token exchanged from the team login key).",
  });
  new CfnOutput(scope, "ParticipantMcpUrl", {
    value: `${portalLambda.url.url}mcp`,
    description:
      "Participant Streamable HTTP MCP URL (Cognito OAuth; configure explicitly before use).",
  });

  const coordinationBucket =
    args.executionArtifactBucket ??
    coordinationPluginBucket(scope, args.problemsCoordinationBundles);
  // [Issue #3152] Created alongside the plugin bucket and on the same condition:
  // an event with no coordination problem has nothing to submit, and a bucket
  // nothing writes to is standing cost for no behaviour.
  const artifactBucket = coordinationBucket
    ? new CoordinationArtifactBucket(scope, "CoordinationArtifacts").bucket
    : undefined;
  const coordinationDispatcher = new CoordinationDispatcherLambda(scope, "CoordinationDispatcher", {
    portalSessionSecret,
    deploymentsTable: args.deploymentsTable,
    eventsTable: args.eventsTable,
    environmentName: args.environmentName,
    // config layer: 問題の coordination plugin path を scope resolver へ渡す。
    problemsCoordination: args.problemsCoordination,
    // plugin.mjs を materialize する bucket (宣言問題がある時のみ)。
    ...(coordinationBucket
      ? {
          pluginBucket: coordinationBucket,
          ...(args.executionArtifactBucket ? { pluginKeyPattern: "plugins/*" } : {}),
        }
      : {}),
    ...(artifactBucket ? { artifactBucket } : {}),
    // data layer: 純 SQL profile では table が無いので、seam が SQL executor を組み立てるための
    // backend 三点を渡す。 dynamodb default では env も IAM も増えない。
    ...(args.controlDataBackend ? { controlDataBackend: args.controlDataBackend } : {}),
    ...(args.tursoDatabaseUrl ? { tursoDatabaseUrl: args.tursoDatabaseUrl } : {}),
    ...(args.tursoAuthTokenParameterName
      ? { tursoAuthTokenParameterName: args.tursoAuthTokenParameterName }
      : {}),
  });
  new CfnOutput(scope, "CoordinationDispatcherApiUrl", {
    value: coordinationDispatcher.url.url,
    description:
      "Coordination Dispatcher Lambda Function URL (scoped IAM、 参加者セッショントークン認証)。",
  });

  const portal = new ParticipantPortalHosting(scope, "ParticipantPortal");
  const baseConfig =
    args.runtimeConfig === "default-dev-mock"
      ? DEFAULT_DEV_MOCK_RUNTIME_CONFIG(args.region)
      : args.runtimeConfig;
  portal.deployRuntimeConfig({
    ...baseConfig,
    apiBaseUrl: portalLambda.url.url,
    mode: "backend",
    // #1420: 専用 coordination dispatcher の Function URL を portal へ配る (slot が叩く)。
    coordinationApiUrl: coordinationDispatcher.url.url,
  });
  new CfnOutput(scope, "ParticipantPortalUrl", {
    value: portal.distributionUrl,
    description: "Participant Portal CloudFront URL.",
  });

  return {
    participantPortalLambda: portalLambda.fn,
    participantPortalUrl: portal.distributionUrl,
    // [#2324] 採点 Lambda が tick batch を async Invoke する先 (caller が grantInvoke + env)。
    coordinationDispatcherLambda: coordinationDispatcher.fn,
    ...(artifactBucket ? { coordinationArtifactBucket: artifactBucket } : {}),
  };
}

/**
 * #1420: coordination plugin を宣言した問題がある時だけ bundle bucket を作る
 * (= 0 件なら undefined を返し、 dispatcher は importer 未配線で全 route not_configured)。
 */
function coordinationPluginBucket(
  scope: Construct,
  bundles: Readonly<Record<string, string>>,
): IBucket | undefined {
  if (Object.keys(bundles).length === 0) return undefined;
  return new CoordinationPluginBundle(scope, "CoordinationPluginBundle", { bundles }).bucket;
}
