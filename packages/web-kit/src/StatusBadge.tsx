import Badge from "@cloudscape-design/components/badge";
import type { ReactNode } from "react";

/**
 * Issue #1366: 共有 status badge wrapper。
 *
 * デザインシステムで固定された 5 tone
 * (success / warning / error / info / pending) を Cloudscape `<Badge>` の color に lock する。
 *
 * - 直接 `<Badge color="green">` を書かない。 意味 (= tone) を経由することで、 後から
 *   event status / deploy status の色変更を全 SPA 一括で行える。
 */
export type StatusTone = "success" | "warning" | "error" | "info" | "pending";

/**
 * Cloudscape Badge は `green / blue / red / grey / severity-*` を palette として持つ。
 * "warning" は意味上 amber が欲しいので `severity-medium` (amber 系) を割り当てる。
 * これにより、 5 tone がすべて視覚的に区別される。
 */
const TONE_TO_COLOR: Record<StatusTone, "green" | "blue" | "red" | "grey" | "severity-medium"> = {
  success: "green",
  warning: "severity-medium",
  error: "red",
  info: "blue",
  pending: "grey",
};

export interface StatusBadgeProps {
  readonly tone: StatusTone;
  readonly children: ReactNode;
}

export function StatusBadge({ tone, children }: StatusBadgeProps) {
  return <Badge color={TONE_TO_COLOR[tone]}>{children}</Badge>;
}
