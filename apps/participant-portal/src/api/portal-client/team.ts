import type { PortalSessionResponse, TeamDivisionView } from "@tenkacloud/portal-contracts";
import { portalFetch } from "./fetch";
import type { ParticipantTeamView, ScoreEventsResponse } from "./types";

/**
 * Team-scoped endpoints (= 1 sessionToken から引ける self view + 自チームの全体集計)。
 *   - createPortalSession: チームログインキーを期限付きの session token に交換
 *   - getPortalMe: team + N 問題の集約 view
 *   - updateTeamName: 表示用 team 名を patch
 *   - sendDivisionInstruction: AI のみの部門が開始前に 1 回だけ出す指示
 *   - getScoreEvents: 自チームのスコア変動履歴 (時系列降順)
 *
 * 「自チーム全体」 の cross-cut 系を team モジュールに集約。 個別 problem に閉じた
 * call は `problems.ts` / `scoring.ts` 側に置く。
 */

/**
 * `POST /portal/session`。チームログインキーを送る唯一の call で、以降は返された token だけを使う。
 */
export async function createPortalSession(
  apiBaseUrl: string,
  teamLoginKey: string,
): Promise<PortalSessionResponse> {
  return (await portalFetch<PortalSessionResponse>(apiBaseUrl, "portal/session", teamLoginKey, {
    method: "POST",
  })) as PortalSessionResponse;
}

/**
 * `GET /portal/me` を `Authorization: Bearer <sessionToken>` で呼び、
 * `ParticipantTeamView` (= team + problems[]) を返す。
 */
export async function getPortalMe(
  apiBaseUrl: string,
  sessionToken: string,
  signal?: AbortSignal,
): Promise<ParticipantTeamView> {
  return (await portalFetch<ParticipantTeamView>(apiBaseUrl, "portal/me", sessionToken, {
    signal,
  })) as ParticipantTeamView;
}

/**
 * 競技者の表示用チーム名を team scope で更新する (`PATCH /portal/me { teamName }`)。
 * 全 deployment 行に伝播する (Lambda 側で並列 Update)。
 */
export async function updateTeamName(
  apiBaseUrl: string,
  sessionToken: string,
  teamName: string,
  signal?: AbortSignal,
): Promise<ParticipantTeamView> {
  return (await portalFetch<ParticipantTeamView>(apiBaseUrl, "portal/me", sessionToken, {
    method: "PATCH",
    body: { teamName },
    throwOn400: true,
    signal,
  })) as ParticipantTeamView;
}

/**
 * Issue #3591: `POST /portal/me/division/instruction`。受け付けるのは開始前の 1 回だけで、
 * 送信済み・開始後は 409 (`PortalValidationError`) になる。
 */
export async function sendDivisionInstruction(
  apiBaseUrl: string,
  sessionToken: string,
  text: string,
): Promise<TeamDivisionView> {
  return (await portalFetch<TeamDivisionView>(
    apiBaseUrl,
    "portal/me/division/instruction",
    sessionToken,
    { method: "POST", body: { text }, throwOn400: true, throwOn409: true },
  )) as TeamDivisionView;
}

/**
 * `GET /portal/me/score-events` を `Authorization: Bearer <sessionToken>` で呼ぶ。
 * occurredAt 降順で 100 件まで。team の全 deployment 横断で merge 済。
 */
export async function getScoreEvents(
  apiBaseUrl: string,
  sessionToken: string,
  signal?: AbortSignal,
): Promise<ScoreEventsResponse> {
  return (await portalFetch<ScoreEventsResponse>(
    apiBaseUrl,
    "portal/me/score-events",
    sessionToken,
    { signal },
  )) as ScoreEventsResponse;
}
