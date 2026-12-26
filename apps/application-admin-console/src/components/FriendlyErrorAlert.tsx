import Alert from "@cloudscape-design/components/alert";
import Box from "@cloudscape-design/components/box";
import type { FriendlyError } from "../lib/friendly-error";

/**
 * Issue #665: backend error を人間可読に表示する Alert。
 * title + hint を表示し、 raw JSON は出さない。
 */
export function FriendlyErrorAlert({ error }: { readonly error: FriendlyError }) {
  return (
    <Alert type="error" header={error.title}>
      {error.hint ? <Box variant="p">{error.hint}</Box> : null}
    </Alert>
  );
}
