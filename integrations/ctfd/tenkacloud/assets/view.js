CTFd._internal.challenge.data = undefined;
CTFd._internal.challenge.renderer = null;
CTFd._internal.challenge.preRender = () => {
  // The CTFd template renderer owns the challenge markup.
};
CTFd._internal.challenge.render = null;

function exerciseView(state, ja) {
  const text = (en, jp) => (ja ? jp : en);
  switch (state) {
    case "key":
      return { key: true, action: "read", label: text("Continue", "次へ") };
    case "wait":
      return {
        key: true,
        action: "read",
        label: text("Try again", "もう一度"),
        message: text("Wait ten seconds before retrying.", "10 秒待ってから入力し直してください。"),
      };
    case "assigned":
      return {
        key: true,
        action: "read",
        label: text("Try again", "もう一度"),
        message: text(
          "This key or account is already linked. Ask the organizer.",
          "このキーまたはアカウントは登録済みです。主催者に確認してください。",
        ),
      };
    case "team_limit":
      return {
        action: "start",
        label: text("Try again", "もう一度"),
        message: text(
          "Stop another environment for your team first.",
          "先に自分のチームの別の環境を停止してください。",
        ),
      };
    case "capacity":
      return {
        action: "read",
        label: text("Stop waiting", "待機をやめる"),
        message: text(
          "No capacity available. Keep this dialog open to retry every 10 seconds for up to a minute.",
          "空きがありません。この画面を開いたままにすると、最長 1 分間、10 秒ごとに起動を試みます。",
        ),
      };
    case "busy":
      return {
        action: "start",
        label: text("Try again", "もう一度"),
        message: text(
          "Still full. Try again later.",
          "まだ空きがありません。しばらく待ってください。",
        ),
      };
    case "stopped":
      return { action: "start", label: text("Start environment", "環境を起動する") };
    case "accepted":
    case "starting":
    case "stopping":
      return { poll: true, message: text("Preparing…", "準備しています") };
    case "running":
      return { ready: true, label: text("Open environment", "環境を開く") };
    case "error":
      return {
        action: "start",
        label: text("Try again", "もう一度"),
        message: text("The environment could not start.", "環境を起動できませんでした。"),
      };
    default:
      return {
        action: "read",
        label: text("Try again", "もう一度"),
        message: text("The environment is unavailable.", "環境を利用できません。"),
      };
  }
}

function showEntries(links, view, data) {
  if (view.ready) {
    for (const item of data.links || []) {
      const url = new URL(item.url);
      if (!["http:", "https:"].includes(url.protocol)) continue;
      const link = document.createElement("a");
      link.className = links.childElementCount ? "btn btn-link" : "btn btn-primary";
      link.textContent = data.links.length > 1 ? item.name : view.label;
      link.href = url.href;
      link.target = "_blank";
      link.rel = "noopener noreferrer";
      links.append(link);
    }
  }
}
function bindTenkaCloudRuntime() {
  const root = document.getElementById("tenkacloud-runtime");
  if (!root || root.dataset.bound) return;
  root.dataset.bound = "true";
  const ja = (document.documentElement.lang || navigator.language).startsWith("ja");
  const field = root.querySelector("[data-key]");
  const input = field.querySelector("input");
  const status = root.querySelector("[role=status]");
  const links = root.querySelector("[data-links]");
  const action = root.querySelector("[data-action]");
  const stop = root.querySelector("[data-stop]");
  const modal = root.closest(".modal");
  // Admin preview renders the same challenge content without a modal wrapper.
  const challenge = root.closest(".modal-content") || modal;
  const answer = challenge?.querySelector("#challenge-input");
  const send = challenge?.querySelector("#challenge-submit");
  field.querySelector("label").textContent = ja
    ? "チームのキー（主催者から受け取ったもの）"
    : "Team key from the organizer";
  stop.textContent = ja ? "環境を停止する" : "Stop environment";
  let timer;
  let retryUntil = 0;
  let closed = false;
  let legacy = false;
  const original = CTFd.pages?.challenge?.submitChallenge;
  const submit = (id, submission, preview) => {
    if (String(id) !== root.dataset.challengeId) return original(id, submission, preview);
    return submitTenkaCloud(id, submission, preview);
  };
  if (original) CTFd.pages.challenge.submitChallenge = submit;
  const clear = () => {
    closed = true;
    clearTimeout(timer);
    input.value = "";
    if (CTFd.pages?.challenge?.submitChallenge === submit)
      CTFd.pages.challenge.submitChallenge = original;
  };
  modal?.addEventListener("hidden.bs.modal", clear, { once: true });
  CTFd.lib.$(modal).off("hidden.bs.modal.tenkacloud").on("hidden.bs.modal.tenkacloud", clear);
  function scheduleRetry(state) {
    if (state === "capacity") {
      if (!retryUntil) retryUntil = Date.now() + 60000;
      if (Date.now() + 10000 <= retryUntil) {
        timer = setTimeout(() => {
          if (Date.now() <= retryUntil) void perform("start");
          else render("busy");
        }, 10000);
      } else {
        retryUntil = 0;
        return "busy";
      }
    } else if (state !== "starting") {
      retryUntil = 0;
    }
    return state;
  }
  function render(state, data = {}) {
    if (closed || !root.isConnected) return;
    const view = exerciseView(scheduleRetry(state), ja);
    field.hidden = !view.key;
    action.hidden = !view.action;
    action.textContent = view.label || "";
    action.onclick = () => perform(view.action);
    stop.hidden = !view.ready;
    for (const control of [answer, send]) if (control) control.hidden = !view.ready;
    status.textContent = view.message || "";
    links.replaceChildren();
    showEntries(links, view, data);
    if (view.poll) timer = setTimeout(() => perform("read"), 1500);
  }
  function receive(response, result, body) {
    if (response.status === 400 && !result.code && !body.team_key) legacy = true;
    if (!legacy) input.value = "";
    if (!response.ok || !result.success) {
      render(result.code || (legacy ? "key" : "unavailable"));
      return;
    }
    const data = result.data;
    render(data.accessError ? "unavailable" : data.status, data);
  }
  async function perform(operation) {
    if (closed || !root.isConnected) return;
    clearTimeout(timer);
    const body = input.value ? { team_key: input.value } : {};
    render("starting");
    clearTimeout(timer);
    try {
      const response = await CTFd.fetch(
        `/plugins/tenkacloud/runtime/${root.dataset.challengeId}/${operation}`,
        {
          method: "POST",
          headers: { "Content-Type": "application/json" },
          body: JSON.stringify(body),
        },
      );
      const result = await response.json();
      if (closed) return;
      receive(response, result, body);
    } catch {
      render("unavailable");
    }
  }
  stop.onclick = () => perform("stop");
  void perform("read");
}
CTFd._internal.challenge.postRender = () => {
  setTimeout(bindTenkaCloudRuntime, 0);
};
CTFd._internal.challenge.submit = (preview) =>
  submitTenkaCloud(
    Number(CTFd.lib.$("#challenge-id").val()),
    CTFd.lib.$("#challenge-input").val(),
    preview,
  );
async function submitTenkaCloud(id, submission, preview) {
  const response = await CTFd.fetch(
    `/api/v1/challenges/attempt${preview || CTFd.config.preview ? "?preview=true" : ""}`,
    {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({
        challenge_id: id,
        submission,
        team_key: document.getElementById("tenkacloud-key")?.value || undefined,
      }),
    },
  );
  const result = await response.json();
  return result.data
    ? result
    : {
        success: true,
        data: {
          status: "ratelimited",
          message: (document.documentElement.lang || navigator.language).startsWith("ja")
            ? "採点できません。もう一度お試しください。"
            : "Unable to check this answer. Please try again.",
        },
      };
}
