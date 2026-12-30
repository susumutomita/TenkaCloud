// The visitor starts with one team. Only the visitor plays.

const ACCOUNT = "000000000000";
const HOUR = 3_600_000;

const TEXTS = {
  en: { event: "TenkaCloud Cup", teamName: "Your team" },
  ja: { event: "天下クラウド杯", teamName: "あなたのチーム" },
};

/** Allows the in-page simulator account to be selected without creating a competition. */
export async function register(call, organizer) {
  const admin = (...asked) => call("organizer", organizer.idToken, ...asked);
  await admin("POST", "admin/competitor-accounts", {
    awsAccountId: ACCOUNT,
    competitorRoleName: "TenkaCloud-SimulatorDeploy-Role",
    region: "ap-northeast-1",
  });
  await admin("POST", `admin/competitor-accounts/${ACCOUNT}/verify`, {});
}

/** Creates the visitor's event through the same API as the screens. */
export async function prepare({ attend, call, language }, organizer, problems) {
  const { event, teamName } = TEXTS[language];
  const admin = (...asked) => call("organizer", organizer.idToken, ...asked);
  await register(call, organizer);
  const { eventId, teams } = await admin("POST", "events", {
    name: event,
    problems: problems.map(({ problemId }) => ({ problemId })),
    teams: [{ internalSlug: "team-1", awsAccountId: ACCOUNT }],
  });
  await admin("POST", `events/${eventId}/deploy`, {});
  await attend();
  const [{ teamId, teamLoginKey }] = teams;
  const session = await call("participant", teamLoginKey, "POST", "portal/session", {});
  await call("participant", session.token, "PATCH", "portal/me", { teamName });
  const start = Date.now();
  await admin("PATCH", `events/${eventId}/schedule`, {
    startsAt: new Date(start).toISOString(),
    endsAt: new Date(start + HOUR).toISOString(),
  });
  return { ...session, eventId, teamId, teamName, teamNameSetByCompetitor: true };
}

/** Selects the first screen from the participant API's job identifiers, not from catalog IDs. */
export function initialPlace(problemId, problems) {
  const list = "#/problems";
  if (problemId === null) return { place: list, missing: false };
  const problem = problems.find((problem) => problem.problemId === problemId);
  if (!problem) return { place: list, missing: true };
  if (typeof problem.jobId !== "string" || !problem.jobId)
    throw new Error("The participant's challenge has no job identifier.");
  return { place: `${list}/${encodeURIComponent(problem.jobId)}`, missing: false };
}
