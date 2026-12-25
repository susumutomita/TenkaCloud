import Alert from "@cloudscape-design/components/alert";
import Badge from "@cloudscape-design/components/badge";
import Box from "@cloudscape-design/components/box";
import Button from "@cloudscape-design/components/button";
import ColumnLayout from "@cloudscape-design/components/column-layout";
import Container from "@cloudscape-design/components/container";
import Header from "@cloudscape-design/components/header";
import SpaceBetween from "@cloudscape-design/components/space-between";
import { Markdown, ProblemAuthors } from "@tenkacloud/web-kit";
import { Navigate, useNavigate, useParams } from "react-router";
import { ProblemCostSummary } from "../components/ProblemCostSummary";
import { type AppConfig, isLocalHost } from "../config";
import { localizeOptionalProblem } from "../data/problem-locale";
import { findProblem, type ProblemDetail } from "../data/problems";
import { useI18n, useT } from "../i18n";
import { problemThemeLabel, problemThemeTags } from "../lib/problem-themes";

export function ProblemDetailPage({
  config,
  supportedProblemIds,
  organizerContent,
}: {
  config: AppConfig;
  supportedProblemIds?: ReadonlySet<string>;
  organizerContent?: Pick<ProblemDetail, "description" | "learningGoals" | "i18n" | "authors">;
}) {
  const { problemId } = useParams<{ problemId: string }>();
  const navigate = useNavigate();
  const t = useT();
  const { locale } = useI18n();

  if (!problemId) return <Navigate to="/problems" replace />;
  const problem = localizeOptionalProblem(findProblem(problemId), locale);
  if (!problem || (supportedProblemIds && !supportedProblemIds.has(problemId))) {
    return (
      <SpaceBetween size="l">
        <Header variant="h1">{t("problem_detail.not_found_header")}</Header>
        <Alert type="error">{t("problem_detail.not_found_body", { problemId })}</Alert>
        <Button onClick={() => navigate("/problems")}>{t("problem_detail.back_to_list")}</Button>
      </SpaceBetween>
    );
  }

  const content = isLocalHost(config) ? localizeOptionalProblem(organizerContent, locale) : problem;
  return (
    <SpaceBetween size="l">
      <Header
        variant="h1"
        description={problem.shortDescription}
        actions={
          <Button onClick={() => navigate("/problems")}>{t("problem_detail.back_short")}</Button>
        }
      >
        {problem.name}
      </Header>
      <ProblemAuthors authors={content?.authors} label={t("problem_authors.label")} />

      <Container header={<Header variant="h2">{t("problem_detail.section_overview")}</Header>}>
        <ColumnLayout columns={4} variant="text-grid">
          <Meta label={t("problem_detail.label_category")}>
            <Badge color={problem.category === "Battle" ? "red" : "blue"}>{problem.category}</Badge>
          </Meta>
          <Meta label={t("problem_detail.label_difficulty")}>
            {t(`problem_detail.difficulty_${problem.difficulty}`)}
          </Meta>
          <Meta label={t("problem_detail.label_estimated_duration")}>
            {problem.estimatedDuration}
          </Meta>
          <Meta label={t("problem_detail.label_status")}>
            <Badge color={problem.status === "ready" ? "green" : "blue"}>{problem.status}</Badge>
          </Meta>
        </ColumnLayout>
      </Container>

      {content ? (
        <>
          <Container
            header={<Header variant="h2">{t("problem_detail.section_description")}</Header>}
          >
            {/* Issue #1700: description は markdown (見出し / コードブロック / 画像) を含むため、
            plain pre-wrap でなく web-kit の <Markdown> (marked + DOMPurify sanitize) で描画する。 */}
            <Markdown source={content.description} />
          </Container>

          {!isLocalHost(config) && (
            <Container header={<Header variant="h2">{t("problem_detail.section_cost")}</Header>}>
              <ProblemCostSummary estimate={problem.costEstimate} t={t} />
            </Container>
          )}

          <Container
            header={<Header variant="h2">{t("problem_detail.section_learning_goals")}</Header>}
          >
            <ul>
              {content.learningGoals.map((g) => (
                <li key={g}>{g}</li>
              ))}
            </ul>
          </Container>
        </>
      ) : (
        <Alert type="error">{t("problem_detail.content_unavailable")}</Alert>
      )}

      {!isLocalHost(config) && (
        <Container header={<Header variant="h2">{t("problem_detail.section_endpoints")}</Header>}>
          <SpaceBetween size="s">
            <Box variant="p">{t("problem_detail.endpoints_intro")}</Box>
            <ul>
              {problem.exposedPorts.map((p) => (
                <li key={`${p.name}-${p.port}`}>
                  {p.name} (port {p.port})
                </li>
              ))}
            </ul>
            <Alert type="info" header={t("problem_detail.endpoints_access_header")}>
              {t("problem_detail.endpoints_access_body_pre")}{" "}
              <strong>{t("problem_detail.endpoints_access_strong")}</strong>{" "}
              {t("problem_detail.endpoints_access_body_post")}
            </Alert>
          </SpaceBetween>
        </Container>
      )}

      <Container header={<Header variant="h2">{t("problem_detail.section_tags")}</Header>}>
        <SpaceBetween direction="horizontal" size="xs">
          {problemThemeTags(problem.tags).map((tag) => (
            <Badge key={tag}>{problemThemeLabel(tag, t)}</Badge>
          ))}
        </SpaceBetween>
      </Container>
    </SpaceBetween>
  );
}

function Meta({ label, children }: { label: string; children: React.ReactNode }) {
  return (
    <div>
      <Box variant="awsui-key-label">{label}</Box>
      <div>{children}</div>
    </div>
  );
}
