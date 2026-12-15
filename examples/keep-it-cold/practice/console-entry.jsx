import React from "react";
import { createRoot } from "react-dom/client";
import "@cloudscape-design/global-styles/index.css";
import Alert from "@cloudscape-design/components/alert";
import BreadcrumbGroup from "@cloudscape-design/components/breadcrumb-group";
import Button from "@cloudscape-design/components/button";
import Header from "@cloudscape-design/components/header";
import Link from "@cloudscape-design/components/link";
import SpaceBetween from "@cloudscape-design/components/space-between";
import Table from "@cloudscape-design/components/table";
import Tabs from "@cloudscape-design/components/tabs";
import "../src/console.css";
import "./console-workspace.css";

// These are the components used by the pinned standalone Simulator console.
import CloudWatchLogsView from "../src/cloudwatch-logs.jsx";
import ConsoleHome from "../src/console-home.jsx";
import GlobalNavigation from "../src/global-navigation.jsx";
import { LocaleProvider, useLocale } from "../src/i18n.jsx";
import IAMAccessView from "../src/iam-access.jsx";
import LambdaView from "../src/lambda.jsx";
import S3Settings from "../src/s3-settings.jsx";
import { practiceBucket } from "./console-contract.mjs";
import { consoleRequest } from "./console-mailbox.mjs";

const region = "ap-northeast-1";
// Expose only mounted views supported by the exercise mailbox, never the full guest catalog.
const capabilities = Object.freeze({
  services: Object.freeze({
    iam: Object.freeze({}),
    lambda: Object.freeze({}),
    logs: Object.freeze({}),
    s3: Object.freeze({}),
  }),
});
const noop = () => undefined;

function PracticeConsole({ request, onBlockedAction }) {
  const { t } = useLocale();
  const [service, setService] = React.useState("home");
  const [lambdaOpened, setLambdaOpened] = React.useState(false);
  const [logsOpened, setLogsOpened] = React.useState(false);
  const [s3Opened, setS3Opened] = React.useState(false);
  const [s3Busy, setS3Busy] = React.useState(false);
  const [saving, setSaving] = React.useState(false);
  const workspace = React.useRef(null);
  const previous = React.useRef(service);
  const homeLabel = t("Console Home", "コンソールのホーム");
  const principal = t("Practice session", "演習セッション");

  function navigate(target) {
    // Home uses the parent product; a Logs search result uses its child route.
    const next = target === "cloudwatch" ? "logs" : target;
    if (saving || s3Busy || !["home", "lambda", "logs", "s3", "iam"].includes(next)) return;
    if (next === "lambda") setLambdaOpened(true);
    if (next === "logs") setLogsOpened(true);
    if (next === "s3") setS3Opened(true);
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
        saving={saving || s3Busy}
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
      {service === "iam" && (
        <section aria-label="IAM" data-practice-view="iam" tabIndex={-1}>
          <IAMAccessView request={request} onBack={() => navigate("home")} />
        </section>
      )}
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
      {s3Opened && (
        <section
          aria-label="Amazon S3"
          data-practice-view="s3"
          hidden={service !== "s3"}
          tabIndex={-1}
        >
          <S3Workspace request={request} onBusy={setS3Busy} onHome={() => navigate("home")} />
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

function S3Workspace({ request, onBusy, onHome }) {
  const { t } = useLocale();
  const [buckets, setBuckets] = React.useState([]);
  const [bucket, setBucket] = React.useState("");
  const [tab, setTab] = React.useState("objects");
  const [objects, setObjects] = React.useState(null);
  const [incident, setIncident] = React.useState("");
  const [reading, setReading] = React.useState(false);
  const [saving, setSaving] = React.useState(false);
  const [error, setError] = React.useState("");
  const running = React.useRef(false);
  const busy = reading || saving;
  React.useEffect(() => {
    onBusy(busy);
  }, [busy, onBusy]);

  const runRead = React.useCallback(
    async (path, accept) => {
      if (running.current) return;
      running.current = true;
      setReading(true);
      setError("");
      try {
        accept(await (await request(path)).json());
      } catch (e) {
        setError(e.message);
      } finally {
        running.current = false;
        setReading(false);
      }
    },
    [request],
  );

  function refresh() {
    if (!bucket) void runRead("/practice/s3/buckets", setBuckets);
    else void runRead(`/${bucket}?list-type=2`, setObjects);
  }
  React.useEffect(() => {
    void runRead("/practice/s3/buckets", setBuckets);
  }, [runRead]);

  function openBucket(name) {
    if (busy || name !== practiceBucket) return;
    setBucket(name);
    setTab("objects");
    setObjects(null);
    setIncident("");
    void runRead(`/${name}?list-type=2`, setObjects);
  }

  const readPermissions = React.useCallback(
    async (path, options) => {
      if (options?.method === "PUT") return request(path, options);
      setReading(true);
      try {
        return await request(path, options);
      } finally {
        setReading(false);
      }
    },
    [request],
  );

  const label = t("General purpose buckets", "汎用バケット");
  const breadcrumbs = [
    { text: t("Console Home", "コンソールのホーム"), href: "#/home" },
    { text: "Amazon S3", href: "#/s3" },
    ...(bucket ? [{ text: bucket, href: "#/s3/bucket" }] : []),
  ];
  return (
    <SpaceBetween size="m">
      <div className="practice-console-breadcrumb">
        <BreadcrumbGroup
          ariaLabel={t("Breadcrumbs", "パンくずリスト")}
          items={breadcrumbs}
          onFollow={(event) => {
            event.preventDefault();
            if (busy) return;
            if (event.detail.href === "#/home") onHome();
            if (event.detail.href === "#/s3") {
              setBucket("");
              setError("");
              void runRead("/practice/s3/buckets", setBuckets);
            }
          }}
        />
      </div>
      {error && <Alert type="error">{error}</Alert>}
      {!bucket ? (
        <Table
          header={
            <Header
              actions={
                <Button disabled={busy} onClick={refresh}>
                  {t("Refresh", "更新")}
                </Button>
              }
            >
              {label}
            </Header>
          }
          loading={reading}
          loadingText={t("Loading buckets", "バケットを読み込み中")}
          empty={!error ? t("No buckets", "バケットがありません") : undefined}
          items={buckets}
          columnDefinitions={[
            {
              id: "name",
              header: t("Bucket name", "バケット名"),
              cell: (name) => (
                <Link
                  href="#/s3/bucket"
                  onFollow={(e) => {
                    e.preventDefault();
                    openBucket(name);
                  }}
                >
                  {name}
                </Link>
              ),
            },
          ]}
        />
      ) : (
        <>
          <Header variant="h1">{bucket}</Header>
          <Tabs
            activeTabId={tab}
            onChange={({ detail }) => {
              if (!busy) {
                setError("");
                setTab(detail.activeTabId);
              }
            }}
            tabs={[
              {
                id: "objects",
                label: t("Objects", "オブジェクト"),
                disabled: busy && tab !== "objects",
                content: (
                  <SpaceBetween size="s">
                    <Header
                      variant="h2"
                      actions={
                        <Button disabled={busy} onClick={refresh}>
                          {t("Refresh", "更新")}
                        </Button>
                      }
                    >
                      {t("Objects", "オブジェクト")}
                      {objects !== null ? ` (${objects.count})` : ""}
                    </Header>
                    {objects?.count === 0 && <p>{t("No objects", "オブジェクトがありません")}</p>}
                    {incident && <pre>{incident}</pre>}
                    {!!objects?.names?.length && (
                      <Table
                        items={objects.names}
                        columnDefinitions={[
                          {
                            id: "key",
                            header: t("Key", "キー"),
                            cell: (name) => (
                              <Button
                                variant="inline-link"
                                disabled={busy}
                                onClick={() =>
                                  runRead(`/${bucket}/incident-report.txt`, setIncident)
                                }
                              >
                                {name}
                              </Button>
                            ),
                          },
                        ]}
                      />
                    )}
                  </SpaceBetween>
                ),
              },
              {
                id: "permissions",
                label: t("Permissions", "アクセス許可"),
                disabled: busy && tab !== "permissions",
                content: (
                  <S3Settings
                    bucket={bucket}
                    tab="permissions"
                    request={readPermissions}
                    onSaving={setSaving}
                  />
                ),
              },
            ]}
          />
        </>
      )}
    </SpaceBetween>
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
