import Box from "@cloudscape-design/components/box";
import Container from "@cloudscape-design/components/container";
import CopyToClipboard from "@cloudscape-design/components/copy-to-clipboard";
import ExpandableSection from "@cloudscape-design/components/expandable-section";
import Header from "@cloudscape-design/components/header";
import Link from "@cloudscape-design/components/link";
import SpaceBetween from "@cloudscape-design/components/space-between";
import { useI18n, useT } from "../i18n";

const catalog = "https://github.com/susumutomita/TenkaCloudChallenge";
const manual = "https://tenkacloud.com/docs/manual/problem-author/";

export function AiProblemAuthor() {
  const t = useT();
  const { locale } = useI18n();
  const localizedManual = locale === "en" ? `${manual}index.en.html` : manual;
  const prompt = t("ai_problem_author.prompt", { catalog, manual: localizedManual });
  return (
    <Container header={<Header variant="h2">{t("ai_problem_author.title")}</Header>}>
      <SpaceBetween size="s">
        <Box>{t("ai_problem_author.summary")}</Box>
        <SpaceBetween direction="horizontal" size="s" alignItems="center">
          <CopyToClipboard
            variant="button"
            textToCopy={prompt}
            copyButtonText={t("ai_problem_author.copy")}
            copyButtonAriaLabel={t("ai_problem_author.copy")}
            copySuccessText={t("ai_problem_author.copied")}
            copyErrorText={t("ai_problem_author.copy_error")}
          />
          <Link href={localizedManual}>{t("ai_problem_author.manual")}</Link>
        </SpaceBetween>
        <ExpandableSection headerText={t("ai_problem_author.preview")}>
          <pre style={{ whiteSpace: "pre-wrap", overflowWrap: "anywhere", margin: 0 }}>
            {prompt}
          </pre>
        </ExpandableSection>
      </SpaceBetween>
    </Container>
  );
}
