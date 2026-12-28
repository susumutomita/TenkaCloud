// The competition that a visitor finds: the event, and the teams that play against them. All of
// them use the same API as the screens.

const ACCOUNT = "000000000000";
const MINUTE = 60_000;

const TEXTS = {
  en: {
    event: "TenkaCloud Cup",
    you: "Your team",
    others: ["Sakura (practice)", "Fuji (practice)", "Kiso (practice)"],
  },
  ja: {
    event: "天下クラウド杯",
    you: "あなたのチーム",
    others: ["桜(練習相手)", "富士(練習相手)", "木曽(練習相手)"],
  },
};

const wait = (milliseconds) => new Promise((done) => setTimeout(done, milliseconds));

/** Creates the event of the visitor's choice and starts it. */
export async function prepare({ attend, call, language }, key, choice) {
  const texts = TEXTS[language];
  const organizer = await call("organizer", "", "POST", "host/login", { key });
  const admin = (...asked) => call("organizer", organizer.idToken, ...asked);
  await admin("POST", "admin/competitor-accounts", {
    awsAccountId: ACCOUNT,
    competitorRoleName: "TenkaCloud-SimulatorDeploy-Role",
    region: "ap-northeast-1",
  });
  await admin("POST", `admin/competitor-accounts/${ACCOUNT}/verify`, {});
  const alone = choice.alone === true;
  const names = alone ? [texts.you] : [texts.you, ...texts.others];
  const event = await admin("POST", "events", {
    name: texts.event,
    problems: [{ problemId: choice.problem }],
    teams: names.map((_, at) => ({ internalSlug: `team-${at + 1}`, awsAccountId: ACCOUNT })),
  });
  await admin("POST", `events/${event.eventId}/deploy`, {});
  await attend();
  const teams = [];
  for (const [at, name] of names.entries()) {
    const { teamId, teamLoginKey } = event.teams[at];
    const session = await call("participant", teamLoginKey, "POST", "portal/session", {});
    await call("participant", session.token, "PATCH", "portal/me", { teamName: name });
    const { eventId } = event;
    teams.push({ ...session, eventId, teamId, teamName: name, teamNameSetByCompetitor: true });
  }
  const start = Date.now();
  await admin("PATCH", `events/${event.eventId}/schedule`, {
    startsAt: new Date(start).toISOString(),
    endsAt: new Date(start + 60 * MINUTE).toISOString(),
  });
  const [participant, ...others] = teams;
  return { organizer, participant, others };
}

/** Finds the answer as a visitor does: in the console of the team's own account. */
async function read({ ask, call }, team, problem) {
  const query = new URLSearchParams({ jobId: problem.jobId });
  const asked = `portal/me/console-signin-url?${query}`;
  const { loginUrl } = await call("participant", team.token, "GET", asked);
  const visitor = team.teamId;
  await ask({
    screen: "cloud",
    visitor,
    method: "POST",
    target: "/_simulator/login",
    headers: ["content-type", "application/x-www-form-urlencoded"],
    body: new URL(loginUrl).hash.slice(1),
  });
  const page = await ask({ screen: "cloud", visitor, target: "/_simulator/console/parameter" });
  return /TC\{[^}<]*\}/u.exec(page.text)?.[0];
}

/** Lets the other teams play, each at its own pace. */
export async function enter(world, others) {
  const play = async (team, at) => {
    await wait((0.7 + at * 1.6) * MINUTE);
    const { problems } = await world.call("participant", team.token, "GET", "portal/me");
    for (const problem of problems) {
      const submit = (flag) =>
        world.call("participant", team.token, "POST", "portal/me/submit-flag", {
          problemId: problem.problemId,
          flag,
        });
      if (at !== 1) await submit("TC{hello}");
      await wait(0.6 * MINUTE);
      const flag = await read(world, team, problem);
      if (flag) await submit(flag);
    }
  };
  await Promise.all(others.map(play));
}
