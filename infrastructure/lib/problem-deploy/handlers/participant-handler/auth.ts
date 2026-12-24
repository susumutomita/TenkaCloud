/**
 * `Authorization: Bearer <credential>` から資格情報を取り出す。形式不正は `undefined` を返し、
 * route 側で 401。
 *
 * ここで形式を見るのは、不正値で DDB Query する前に早期に弾くため (DDB の存在確認時間が
 * 攻撃者に漏れる timing oracle を防ぐ)。長さを固定・上限付きで直接 match し、空白や末尾の
 * 無制限な split も避ける。
 */
function bearer(authorizationHeader: string | undefined, shape: RegExp): string | undefined {
  return shape.exec(authorizationHeader?.trim() ?? "")?.[1];
}

/**
 * `POST /portal/session` だけが受け取る teamLoginKey。
 * `crypto.randomBytes(32).toString("base64url")` で生成される 43 文字 base64url。
 */
export function extractLoginKey(authorizationHeader: string | undefined): string | undefined {
  return bearer(authorizationHeader, /^Bearer[ \t]+([A-Z\d_-]{43})$/i);
}

/**
 * それ以外の参加者 route が受け取るセッショントークンの候補。`.` を含むので teamLoginKey は
 * 一致しない。正しい形式と真正性は sealer (`portal-session.ts`) が判定する。
 */
export function extractSessionToken(authorizationHeader: string | undefined): string | undefined {
  return bearer(authorizationHeader, /^Bearer[ \t]+([A-Z\d]{1,8}\.[A-Z\d_-]{1,160})$/i);
}
