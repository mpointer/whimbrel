// The top of the Conversations section, the one chat view (P1 item 4): a greeting, one Ask field and the preset questions (core's
// starter prompts); the conversation list under it is the recent conversations. No name in the greeting: the app does not guess one.
import { useEffect, useState } from "react";
import { chatStarterPrompts, openAiSettings } from "../api";
import type { StarterPromptView } from "../generated/types";
import { useL10n } from "../l10n";
import { useAskState } from "../library/redesign/askState";
import { askReadiness } from "../library/redesign/findModel";
import { WButton, WIcon, WSectionLabel } from "../system";
import { localizedVoice, voiceText } from "../today/layoutModel";
import { useSkin } from "../useSkin";
import { startConversation } from "./nav";

/** "Good morning", "Good afternoon" or "Good evening" by the hour (the same hours as the Mac). */
export function greeting(hour: number, t: (key: string) => string): string {
  if (hour >= 5 && hour < 12) return t("Good morning");
  if (hour >= 12 && hour < 18) return t("Good afternoon");
  return t("Good evening");
}

export function ChatStart() {
  const { t, lang } = useL10n();
  const skin = useSkin();
  const readiness = askReadiness(useAskState());
  const [text, setText] = useState("");
  const [presets, setPresets] = useState<StarterPromptView[]>([]);
  useEffect(() => {
    let alive = true;
    chatStarterPrompts().then((p) => alive && setPresets(p), () => {});
    return () => {
      alive = false;
    };
  }, []);
  const ask = (question: string) => {
    const words = question.trim();
    if (words) startConversation({ kind: "everything" }, words);
  };
  const placeholder = voiceText(localizedVoice(skin.skin, lang), "askPlaceholder");
  return (
    <section className="th-chat-start" aria-labelledby="th-chat-greeting">
      <h2 id="th-chat-greeting" className="th-chat-greeting">
        {greeting(new Date().getHours(), t)}
      </h2>
      {readiness === "unavailable" ? (
        <WButton icon="spark" onClick={() => void openAiSettings()}>
          {t("Set up an AI provider")}
        </WButton>
      ) : (
        <form
          className="th-chat-field"
          onSubmit={(e) => {
            e.preventDefault();
            ask(text);
            setText("");
          }}
        >
          <WIcon name="spark" />
          <input type="text" data-conv-new="" value={text} onChange={(e) => setText(e.target.value)} aria-label={placeholder} placeholder={placeholder} />
          <WButton type="submit" variant="primary" disabled={text.trim() === "" || readiness !== "ready"}>
            {t("Ask")}
          </WButton>
        </form>
      )}
      {presets.length > 0 && readiness !== "unavailable" ? (
        <div className="th-chat-presets" role="group" aria-labelledby="th-chat-presets-label">
          <WSectionLabel id="th-chat-presets-label">{t("Try asking")}</WSectionLabel>
          <div className="th-chat-preset-row">
            {presets.map((p) => (
              <WButton key={p.id} icon="spark" disabled={readiness !== "ready"} onClick={() => ask(p.query)}>
                {p.title}
              </WButton>
            ))}
          </div>
        </div>
      ) : null}
      <WSectionLabel id="th-chat-recents">{t("Recent conversations")}</WSectionLabel>
    </section>
  );
}
