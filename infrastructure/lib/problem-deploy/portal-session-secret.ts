import { RemovalPolicy } from "aws-cdk-lib";
import { PolicyDocument, PolicyStatement } from "aws-cdk-lib/aws-iam";
import { type ISecret, Secret } from "aws-cdk-lib/aws-secretsmanager";
import type { Construct } from "constructs";

/**
 * Issue #3529: 参加者セッショントークンを封印する鍵の元になる秘密。 stack が生成し、 人は値を
 * 扱わない。 `handlers/participant-handler/portal-session.ts` が cold start ごとに 1 回読む。
 *
 * 他の秘密は SSM SecureString (コスト 0) に置くが、 CloudFormation は SecureString を作れない。
 * SSM にするには公開 Lambda へ書き込み権限を渡すか、 配置用の custom resource を足すことになる。
 * それを避けるため、 この 1 件だけは月額課金のある Secrets Manager を使う。
 *
 * 失っても参加者がログインし直すだけなので、 stack と一緒に消す。
 */
export function createPortalSessionSecret(scope: Construct): ISecret {
  return new Secret(scope, "PortalSessionSecret", {
    description: "TenkaCloud participant portal session sealing secret (generated, not for reuse).",
    generateSecretString: { passwordLength: 64, excludePunctuation: true },
    removalPolicy: RemovalPolicy.DESTROY,
  });
}

/** `grantRead` は DescribeSecret も付けるので使わず、 この 1 件の値の読み取りだけを許可する。 */
export function portalSessionSecretRead(secret: ISecret): PolicyDocument {
  return new PolicyDocument({
    statements: [
      new PolicyStatement({
        actions: ["secretsmanager:GetSecretValue"],
        resources: [secret.secretArn],
      }),
    ],
  });
}
