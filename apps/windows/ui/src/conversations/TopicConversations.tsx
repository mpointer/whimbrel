// On a topic's page (redesign flag only; screen 6, parts 4 and 5): the topic's conversations, newest first. The page has no Ask field of its own:
// the shell's one Ask bar, pinned at the foot, asks about this topic while the page shows (a new conversation about the topic's members only,
// attached to the topic from the start).

import { useEffect, useState } from "react";
import { topicConversationsList } from "../api";
import type { ConversationRow } from "../generated/types";
import { t, useL10n } from "../l10n";
import { WIcon } from "../system";
import { updatedLabel } from "./model";
import { openConversation, setTopicShown, useConversationNav } from "./nav";
import "./conversations.css";

export function TopicConversations({ topicId, name }: { topicId: number; name: string }) {
  const { locale } = useL10n();
  const { version } = useConversationNav();
  const [rows, setRows] = useState<ConversationRow[] | null>(null);
  useEffect(() => {
    setTopicShown({ id: topicId, name });
    return () => setTopicShown(null);
  }, [topicId, name]);
  useEffect(() => {
    let live = true;
    topicConversationsList(topicId).then(
      (r) => live && setRows(r),
      () => live && setRows([]),
    );
    return () => {
      live = false;
    };
  }, [topicId, version]);
  const now = Date.now();
  return (
    <section className="field th-cv-topic-section" aria-label={t("Conversations")}>
      <h3 className="section-label">{t("Conversations")}</h3>
      {rows && rows.length > 0 ? (
        <ul className="th-cv-rows" aria-label={t("Conversations about {name}", { name })}>
          {rows.map((row) => (
            <li key={row.id} className="th-cv-row">
              <button type="button" className="th-cv-open" onClick={() => openConversation(row.id)}>
                <span className="th-cv-row-title">
                  {row.starred ? <WIcon name="star" size={14} aria-label={t("Starred")} /> : null}
                  <span>{row.title}</span>
                </span>
                <span className="th-cv-row-meta">{updatedLabel(row.updatedAtUnixMs, now, locale)}</span>
              </button>
            </li>
          ))}
        </ul>
      ) : rows ? (
        <p className="muted small">{t("Nothing yet.")}</p>
      ) : null}
    </section>
  );
}
