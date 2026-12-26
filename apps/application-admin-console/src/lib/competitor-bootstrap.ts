/** 競技者のアカウントに作る IAM ロールのテンプレートと、その手順 (Issue #663)。 */
const TEMPLATES = "susumutomita/TenkaCloud";

export const COMPETITOR_ACCOUNT_ONBOARDING_URL = `https://github.com/${TEMPLATES}/blob/main/infrastructure/templates/README.md`;

/** 競技者は手元にダウンロードして使う。CloudFormation の `TemplateURL` は S3 の URL しか受け付けない (#718)。 */
export const COMPETITOR_BOOTSTRAP_TEMPLATE_URL = `https://raw.githubusercontent.com/${TEMPLATES}/main/infrastructure/templates/competitor-bootstrap.yaml`;

/** 主催者が変えなければ使う Role 名。テンプレートの `RoleName` の `AllowedPattern` に合う。 */
export const COMPETITOR_ROLE_NAME = "TenkaCloud-local-host-deploy-Role";
