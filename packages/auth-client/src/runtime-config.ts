/**
 * Issue #871 / #1246: runtime-config.json URL validators shared by every admin SPA.
 *
 * runtime-config.json は S3 + CloudFront 経由で配信されるため tampering surface は
 * 限定的だが、 万一 bucket compromise / MITM で URL が attacker URL に書き換えられた
 * 場合に frontend が JWT を漏らさないよう、 protocol / host を validate する。
 *
 *   - `isHttpsUrl(value)`: `https://` であることを確認 (= mixed content / MITM 防御)
 *   - `isCognitoDomain(value)`: `https://` かつ host が `.amazoncognito.com` 終端 (= Cognito Hosted UI ドメインの allowlist)
 *   - `isS3TemplateUrl(value)`: `https://` かつ S3 の host (= CloudFormation の `TemplateURL` が受け付ける場所)
 *
 * 検証失敗時は false を返し、 caller を env-based dev fallback に倒す
 * (= production deploy では env が空なので throw に倒れ、 早期に検知できる)。
 */

export function isHttpsUrl(value: string): boolean {
  try {
    return new URL(value).protocol === "https:";
  } catch {
    return false;
  }
}

export function isCognitoDomain(value: string): boolean {
  try {
    const u = new URL(value);
    return u.protocol === "https:" && u.host.endsWith(".amazoncognito.com");
  } catch {
    return false;
  }
}

/** `<bucket>.s3.<region>.amazonaws.com` か `s3.<region>.amazonaws.com/<bucket>`。 */
const S3_HOST = /^(?:[a-z0-9][a-z0-9.-]*\.)?s3[.-][a-z0-9-]+\.amazonaws\.com$/u;

export function isS3TemplateUrl(value: string): boolean {
  try {
    const u = new URL(value);
    return u.protocol === "https:" && S3_HOST.test(u.host);
  } catch {
    return false;
  }
}
