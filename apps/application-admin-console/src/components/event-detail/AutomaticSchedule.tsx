import Alert from "@cloudscape-design/components/alert";
import Box from "@cloudscape-design/components/box";
import Button from "@cloudscape-design/components/button";
import SpaceBetween from "@cloudscape-design/components/space-between";
import type { EventDetail } from "../../api/events-client";
import { inTimeZone, unreadyTeams } from "../../lib/scheduled-times";
import { Field } from "./shared";

type Translate = (key: string, params?: Readonly<Record<string, string | number>>) => string;

/** What only a service with a scheduler of its own offers: it deploys and removes by itself. */
export interface AutomaticSchedule {
  readonly inFlight: boolean;
  readonly onPickDeploy: () => void;
  readonly onPickTeardown: () => void;
  readonly onClear: (time: "deployAt" | "teardownAt") => void;
}

/** A stored time in UTC, and as its organizers chose it. */
export function ScheduledTime({ at, timeZone }: { at: string; timeZone?: string }) {
  const local = inTimeZone(at, timeZone);
  return (
    <SpaceBetween size="xxxs">
      <code>{at}</code>
      {local && (
        <Box variant="small" color="text-body-secondary">
          {local}
        </Box>
      )}
    </SpaceBetween>
  );
}

/** What did not happen at its time, and what an organizer does about it. */
export function ScheduleAlerts({ detail, t }: { detail: EventDetail; t: Translate }) {
  const { heldStart, scheduleError } = detail;
  const waiting = heldStart ? unreadyTeams(detail) : [];
  return (
    <>
      {heldStart && (
        <Alert type="warning" header={t("event_detail.held_header")}>
          <SpaceBetween size="xs">
            <Box>{t("event_detail.held_body", { startsAt: heldStart.startsAt })}</Box>
            <Box>
              {waiting.length > 0
                ? t("event_detail.held_teams", { teams: waiting.join(", ") })
                : t("event_detail.held_all_ready")}
            </Box>
          </SpaceBetween>
        </Alert>
      )}
      {scheduleError && (
        <Alert type="error" header={t(`event_detail.schedule_error_${scheduleError.operation}`)}>
          {t("event_detail.schedule_error_body", {
            message: scheduleError.message,
            since: scheduleError.since,
          })}
        </Alert>
      )}
    </>
  );
}

/** One operation that can be left to the service: when it happens, or that it does not. */
export function AutomaticTimeField({
  at,
  disabled,
  loading,
  name,
  onClear,
  onPick,
  timeZone,
  t,
}: {
  readonly at: string | undefined;
  readonly disabled: boolean;
  readonly loading: boolean;
  readonly name: "deploy" | "teardown";
  readonly onClear: () => void;
  readonly onPick: () => void;
  readonly timeZone: string | undefined;
  readonly t: Translate;
}) {
  return (
    <Box margin={{ top: "m" }}>
      <Field label={t(`event_detail.${name}_at_label`)}>
        <SpaceBetween size="xs">
          {at ? (
            <ScheduledTime at={at} timeZone={timeZone} />
          ) : (
            <Box variant="small" color="text-status-inactive">
              {t(`event_detail.${name}_at_none`)}
            </Box>
          )}
          <SpaceBetween direction="horizontal" size="xs">
            <Button loading={loading} disabled={disabled} onClick={onPick}>
              {t(`event_detail.${name}_at_choose`)}
            </Button>
            {at && (
              <Button disabled={disabled || loading} onClick={onClear}>
                {t("event_detail.schedule_clear")}
              </Button>
            )}
          </SpaceBetween>
        </SpaceBetween>
      </Field>
    </Box>
  );
}
