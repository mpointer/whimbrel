// The one Ask bar (P1, one entry point), pinned at the foot of every main screen: one field and an Ask button. A question opens a new
// conversation in Conversations, the one chat view: about everything, or about the topic on a topic page. Ctrl+K puts the keyboard here:
// the shell sends ASK_BAR_FOCUS_EVENT and, when this bar is on screen with a field, it takes the key; otherwise the header's search
// field does. With no AI provider set up it is the set-up button. Enter in the header's field only searches.
import { useEffect, useRef, useState } from "react";
import { openAiSettings } from "../../api";
import { askTarget } from "../../conversations/model";
import { startConversation } from "../../conversations/nav";
import { useL10n } from "../../l10n";
import { askReadiness } from "../../library/redesign/findModel";
import { headerState, useHeader } from "../../library/redesign/findStore";
import { useAskState } from "../../library/redesign/askState";
import { WButton, WIcon } from "../../system";
import { useSkin } from "../../useSkin";
import { localizedVoice, voiceText } from "../../today/layoutModel";
import { hasFilter } from "../../today/redesign/homeModel";
import type { TabId } from "../../tabs";
import type { PinnedAsk } from "./askBarModel";

/** Sent (cancelable) by the shell on Ctrl+K. The bar cancels it when it takes the keyboard; the shell then leaves the header alone. */
export const ASK_BAR_FOCUS_EVENT = "whimbrel:ask-bar-focus";

export interface ShellAskBarProps {
  tab: TabId;
  ask: PinnedAsk;
  /** The People, Apps and Dates chips are showing above this screen (Home), as they are on the Find page. */
  homeChips: boolean;
}

export function ShellAskBar({ tab, ask, homeChips }: ShellAskBarProps) {
  const { t, lang } = useL10n();
  const skin = useSkin();
  const readiness = askReadiness(useAskState());
  const header = useHeader();
  const [text, setText] = useState("");
  const input = useRef<HTMLInputElement>(null);

  useEffect(() => {
    const onFocus = (e: Event) => {
      if (!input.current) return;
      e.preventDefault();
      input.current.focus();
    };
    window.addEventListener(ASK_BAR_FOCUS_EVENT, onFocus);
    return () => window.removeEventListener(ASK_BAR_FOCUS_EVENT, onFocus);
  }, []);

  if (readiness === "unavailable") {
    return (
      <div className="w-shell-askbar" data-section="ask">
        <div className="th-today-ask">
          <WButton icon="spark" onClick={() => void openAiSettings()}>
            {t("Set up an AI provider")}
          </WButton>
        </div>
      </div>
    );
  }
  // A topic page says so: its question is about that topic, not everything.
  const placeholder = ask.topic ? t("Ask about this topic") : voiceText(localizedVoice(skin.skin, lang), "askPlaceholder");
  const send = () => {
    const question = text.trim();
    if (!question) return;
    // The chips showing (on Home and the Find page) carry into a question about everything; a chip that is not on screen never applies.
    const chips = headerState().filter;
    const filtered = (homeChips || header.findShown) && hasFilter(chips);
    const target = askTarget(tab, ask.topic?.id ?? null, filtered);
    startConversation(target.scope, question, target.scope.kind === "topic" ? (ask.topic?.name ?? null) : null, null, filtered ? chips : null);
    setText("");
  };
  return (
    <div className="w-shell-askbar" data-section="ask" data-ask-bar="">
      <form
        className="th-today-ask"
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
    </div>
  );
}
