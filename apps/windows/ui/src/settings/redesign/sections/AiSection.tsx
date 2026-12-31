import { WSettingsCard } from "../../../system";
import { t } from "../../../l10n";
import { modelField, modelWarningLine, ollamaWarningLine } from "../../aiModel";
import { SectionPageList } from "../PageList";
import type { SectionProps } from "../types";
import { AiKeysCard, AiRoutingCard, WhimbrelAiCard } from "./ai/AiMain";
import { AiCustomServerCard } from "./ai/AiCustomServer";
import { AiSearchModelCard } from "./ai/AiSearchModel";
import { AiTypeSafeCard } from "./ai/AiTypeSafe";
import { AiInstructionsCard, AiUsageCard } from "./ai/AiUsage";
import { useAi } from "./ai/useAi";

/** Settings > AI. The first page is Local-only mode, with where to start while no AI is set up. Then the pages:
 *  Providers (Whimbrel AI, API keys, Ollama, a custom server), Tasks (which model does what, TypeSafe, semantic search) and Usage and
 *  prompts (usage and caps, instructions) (issue 1338). */
export function AiSection({ page, onPage }: SectionProps) {
  const ai = useAi();
  const { settings } = ai;
  if (!settings) return <WSettingsCard title={t("AI")} headingLevel={3} loading={!ai.error} error={ai.error} />;
  switch (page) {
    case "ai.page.providers":
      return (
        <>
          <WhimbrelAiCard view={ai.whimbrel} refreshModels={ai.loadWhimbrelModels} />
          <AiKeysCard ai={ai} settings={settings} />
          <AiRoutingCard ai={ai} settings={settings} part="ollama" />
          <AiCustomServerCard ai={ai} settings={settings} />
        </>
      );
    case "ai.page.tasks":
      return (
        <>
          <AiRoutingCard ai={ai} settings={settings} part="routing" />
          <AiTypeSafeCard />
          <AiSearchModelCard />
        </>
      );
    case "ai.page.usage":
      return (
        <>
          <AiUsageCard ai={ai} settings={settings} />
          <AiInstructionsCard ai={ai} settings={settings} />
        </>
      );
    default:
      return (
        <>
          <AiRoutingCard ai={ai} settings={settings} part="localOnly" />
          <SectionPageList
            section="ai"
            onPage={onPage}
            live={{
              // The warnings the Providers and Tasks cards show, on their rows too, so they are not hidden behind a click.
              "ai.page.providers": settings.ollamaWarning ? { text: ollamaWarningLine(settings.ollamaWarning), tone: "warning" } : null,
              "ai.page.tasks": (() => {
                const w = settings.modelWarnings.find((m) => settings.routing[modelField(m.provider)] === m.model);
                return w ? { text: modelWarningLine(w), tone: "warning" } : null;
              })(),
            }}
          />
        </>
      );
  }
}
