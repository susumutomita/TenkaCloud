import { toErrorMessage } from "@tenkacloud/web-kit";
import { useState } from "react";

export interface Attempts {
  readonly busy: boolean;
  /** Why the last one failed. */
  readonly failure: string | null;
  readonly attempt: (action: () => Promise<unknown>) => void;
}

/** One change at a time, after which `refresh` shows what it did. */
export function useAttempt(refresh: () => Promise<unknown>): Attempts {
  const [busy, setBusy] = useState(false);
  const [failure, setFailure] = useState<string | null>(null);
  const run = async (action: () => Promise<unknown>) => {
    setBusy(true);
    setFailure(null);
    try {
      await action();
      await refresh();
    } catch (cause) {
      setFailure(toErrorMessage(cause));
    } finally {
      setBusy(false);
    }
  };
  return { busy, failure, attempt: (action) => void run(action) };
}
