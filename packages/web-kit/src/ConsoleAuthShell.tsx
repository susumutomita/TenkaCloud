import type { ReactNode } from "react";
import { BrandMark } from "./brand";
import "./console-auth.css";

/**
 * Sign-in shell of the organizer's console (design import: "Application Plane Login.html").
 *
 * Two columns: an ink "stage" on the left (brand + headline + a decorative status card) and a form
 * panel on the right. This component is **presentation only** — it renders the frame, the JA/EN
 * toggle and the decorative card; the step itself (the organizer key, or the organization's
 * identity provider) is passed as `children`. The card is fixed brand chrome, not live data: there
 * is none to show before sign-in.
 */

export interface ConsoleAuthCopy {
  /** Pill next to the wordmark: where this console runs. */
  readonly planeLabel: string;
  readonly eyebrow: string;
  /** Headline is two parts: a normal lead + a muted emphasis tail. */
  readonly headlineLead: string;
  readonly headlineEm: string;
  readonly lede: string;
  readonly kicker: string;
  readonly title: string;
  readonly subtitle: string;
  readonly footEvent: string;
}

export interface ConsoleAuthShellProps {
  readonly copy: ConsoleAuthCopy;
  readonly locale: string;
  readonly onLocale: (code: "ja" | "en") => void;
  /** The sign-in step. */
  readonly children: ReactNode;
}

// Decorative stage card — fixed brand chrome, not the organizer's live data.
const COUNTERS = [
  { tone: "ok", n: "8", l: "COMPLETE" },
  { tone: "info", n: "1", l: "IN PROGRESS" },
  { tone: "err", n: "1", l: "FAILED" },
] as const;

function Opcard() {
  return (
    <div className="opcard">
      <div className="head">
        <span>OPEN ARENA · SEASON 01</span>
        <span className="sb ok" style={{ color: "rgba(255,255,255,0.8)" }}>
          <span className="d" />
          RUNNING
        </span>
      </div>
      <div className="row">
        <span className="name">
          16 teams<span className="sub">8 problems</span>
        </span>
        <span className="sb info">
          <span className="d" />
          DEPLOYING
        </span>
      </div>
      <div className="counters">
        {COUNTERS.map((c) => (
          <div className={`c ${c.tone}`} key={c.l}>
            <div className="n">{c.n}</div>
            <div className="l">
              <span className="d" />
              {c.l}
            </div>
          </div>
        ))}
      </div>
    </div>
  );
}

export function ConsoleAuthShell({ copy, locale, onLocale, children }: ConsoleAuthShellProps) {
  return (
    <div className="tc-console-auth">
      <div className="auth">
        <aside className="stage">
          <div className="brand">
            <BrandMark size={22} />
            <span>
              Tenka<span className="sub">Cloud</span>
            </span>
            <span className="plane">{copy.planeLabel}</span>
          </div>
          <div className="center">
            <div className="eyebrow">{copy.eyebrow}</div>
            <h1>
              <span>{copy.headlineLead}</span>
              <em>{copy.headlineEm}</em>
            </h1>
            <p className="lede">{copy.lede}</p>
            <Opcard />
          </div>
          <div className="stage-foot">
            <span>{copy.footEvent}</span>
          </div>
        </aside>

        <main className="panel">
          <div className="topbar">
            <div className="lang">
              <button
                type="button"
                className={locale === "ja" ? "on" : ""}
                onClick={() => onLocale("ja")}
              >
                JA
              </button>
              <button
                type="button"
                className={locale === "en" ? "on" : ""}
                onClick={() => onLocale("en")}
              >
                EN
              </button>
            </div>
          </div>

          <div className="form-wrap">
            <div className="kicker">{copy.kicker}</div>
            <h2>{copy.title}</h2>
            <p className="subtitle">{copy.subtitle}</p>
            {children}
          </div>
        </main>
      </div>
    </div>
  );
}
