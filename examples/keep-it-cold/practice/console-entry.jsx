import React from "react";
import { createRoot } from "react-dom/client";
import "@cloudscape-design/global-styles/index.css";
import BreadcrumbGroup from "@cloudscape-design/components/breadcrumb-group";
import "../src/console.css";
import "./console-workspace.css";

// These are the components used by the pinned standalone Simulator console.
import CloudWatchLogsView from "../src/cloudwatch-logs.jsx";
import ConsoleHome from "../src/console-home.jsx";
import GlobalNavigation from "../src/global-navigation.jsx";
import { LocaleProvider, useLocale } from "../src/i18n.jsx";
import LambdaView from "../src/lambda.jsx";
import { consoleRequest } from "./console-mailbox.mjs";

const region = "ap-northeast-1";
// Presentation-only: no Config, S3, IAM, or other native console routes are
// exposed by the exercise mailbox. Do not pass the guest's wider service list.
const capabilities = Object.freeze({
  services: Object.freeze({ lambda: Object.freeze({}), logs: Object.freeze({}) }),
});
const noop = () => undefined;

function PracticeConsole({ request, onBlockedAction }) {
  const { t } = useLocale();
  const [service, setService] = React.useState("home");
  const [lambdaOpened, setLambdaOpened] = React.useState(false);
  const [logsOpened, setLogsOpened] = React.useState(false);
  const [saving, setSaving] = React.useState(false);
  const workspace = React.useRef(null);
  const previous = React.useRef(service);
  const homeLabel = t("Console Home", "コンソールのホーム");
  const principal = t("Practice session", "演習セッション");

  function navigate(target) {
    // Home uses the parent product; a Logs search result uses its child route.
    const next = target === "cloudwatch" ? "logs" : target;
    if (saving || (next !== "home" && next !== "lambda" && next !== "logs")) return;
    if (next === "lambda") setLambdaOpened(true);
    if (next === "logs") setLogsOpened(true);
    setService(next);
  }

  React.useEffect(() => {
    if (previous.current === service) return;
    previous.current = service;
    workspace.current
      .querySelector("[data-practice-view]:not([hidden])")
      ?.focus({ preventScroll: true });
  }, [service]);

  return (
    <div className="practice-console-workspace" ref={workspace}>
      <GlobalNavigation
        service={service}
        capabilities={capabilities}
        saving={saving}
        onNavigate={navigate}
        principal={principal}
        authenticationRequired={false}
        apiReferenceHref={`/keep-it-cold/api-reference.html#${t("en", "ja")}`}
        identitySelection={false}
        region={region}
        regions={[region]}
        onRegion={noop}
      />
      <section
        aria-label={homeLabel}
        data-practice-view="home"
        hidden={service !== "home"}
        tabIndex={-1}
      >
        <ConsoleHome
          capabilities={capabilities}
          onNavigate={navigate}
          region={region}
          authenticationRequired={false}
          principal={principal}
          embedded
        />
      </section>
      {logsOpened && (
        <section
          aria-label="CloudWatch Logs"
          data-practice-view="logs"
          hidden={service !== "logs"}
          tabIndex={-1}
        >
          <div className="practice-console-breadcrumb">
            <BreadcrumbGroup
              ariaLabel={t("Breadcrumbs", "パンくずリスト")}
              items={[
                { text: homeLabel, href: "#/home" },
                { text: "CloudWatch Logs", href: "#/cloudwatch/logs" },
              ]}
              onFollow={(event) => {
                event.preventDefault();
                if (event.detail.href === "#/home") navigate("home");
              }}
            />
          </div>
          <CloudWatchLogsView region={region} request={request} readOnly />
        </section>
      )}
      {/* Keep the real Lambda view, unsaved edits and serialized reads alive while Home is open. */}
      {lambdaOpened && (
        <section
          aria-label="Lambda"
          data-practice-view="lambda"
          hidden={service !== "lambda"}
          tabIndex={-1}
        >
          <div className="practice-console-breadcrumb">
            <BreadcrumbGroup
              ariaLabel={t("Breadcrumbs", "パンくずリスト")}
              items={[
                { text: homeLabel, href: "#/home" },
                { text: "Lambda", href: "#/lambda" },
              ]}
              onFollow={(event) => {
                event.preventDefault();
                if (event.detail.href === "#/home") navigate("home");
              }}
            />
          </div>
          <LambdaView
            region={region}
            request={request}
            onSaving={setSaving}
            onIAM={onBlockedAction}
            inlineOnly
          />
        </section>
      )}
    </div>
  );
}

export function mountPracticeConsoleWorkspace(
  container,
  vm,
  onBlockedAction,
  request = consoleRequest(vm),
) {
  const root = createRoot(container);
  const pageLanguage = container.ownerDocument.documentElement.lang;
  root.render(
    <LocaleProvider initialLanguage={pageLanguage === "ja" ? "ja" : "en"} persist={false}>
      <PracticeConsole request={request} onBlockedAction={onBlockedAction} />
    </LocaleProvider>,
  );
  return () => root.unmount();
}
