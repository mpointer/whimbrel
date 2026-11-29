// The Ask bar pinned at the foot of Today (P1): one field and an Ask button. A question opens a new conversation about
// everything in Conversations, the one chat view (owner decision; Today no longer answers in place). Ctrl+K on Today puts
// the keyboard here: the shell sends TODAY_ASK_FOCUS_EVENT and, when this bar is on screen, it takes the key. With no AI
// provider set up it is the set-up button, as the header's Ask control is.
import { useEffect, useRef, useState } from "react";
import { openAiSettings } from "../../api";
import { startConversation } from "../../conversations/nav";
import { useL10n } from "../../l10n";
import { askReadiness } from "../../library/redesign/findModel";
import { headerState } from "../../library/redesign/findStore";
import { useAskState } from "../../library/redesign/askState";
import { WButton, WIcon } from "../../system";
import { useSkin } from "../../useSkin";
import { localizedVoice, voiceText } from "../layoutModel";
import { hasFilter } from "./homeModel";

/** Sent (cancelable) by the shell on Ctrl+K. The bar cancels it when it takes the keyboard; the shell then leaves the header alone. */
export const TODAY_ASK_FOCUS_EVENT = "whimbrel:today-ask-focus";

export function TodayAskBar() {
  const { t, lang } = useL10n();
  const skin = useSkin();
  const readiness = askReadiness(useAskState());
  const [text, setText] = useState("");
  const input = useRef<HTMLInputElement>(null);

  useEffect(() => {
    const onFocus = (e: Event) => {
      if (!input.current) return;
      e.preventDefault();
      input.current.focus();
    };
    window.addEventListener(TODAY_ASK_FOCUS_EVENT, onFocus);
    return () => window.removeEventListener(TODAY_ASK_FOCUS_EVENT, onFocus);
  }, []);

  if (readiness === "unavailable") {
    return (
      <div className="th-today-ask" data-section="today-ask">
        <WButton icon="spark" onClick={() => void openAiSettings()}>
          {t("Set up an AI provider")}
        </WButton>
      </div>
    );
  }
  const placeholder = voiceText(localizedVoice(skin.skin, lang), "askPlaceholder");
  const send = () => {
    const question = text.trim();
    if (!question) return;
    // The People, Apps and Dates chips showing above Home carry into the conversation, as the header's Ask does.
    const chips = headerState().filter;
    startConversation({ kind: "everything" }, question, null, null, hasFilter(chips) ? chips : null);
    setText("");
  };
  return (
    <form
      className="th-today-ask"
      data-section="today-ask"
      onSubmit={(e) => {
        e.preventDefault();
        send();
      }}
    >
      <WIcon name="spark" />
      <input ref={input} type="text" value={text} onChange={(e) => setText(e.target.value)} aria-label={placeholder} aria-keyshortcuts="Control+K" placeholder={placeholder} />
      <span className="w-button-hint" aria-hidden="true">
        Ctrl+K
      </span>
      <WButton type="submit" variant="primary" disabled={text.trim() === "" || readiness !== "ready"}>
        {t("Ask")}
      </WButton>
    </form>
  );
}
