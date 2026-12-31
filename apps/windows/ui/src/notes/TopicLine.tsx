// The topic line under a note: where it is filed, a suggestion, and Choose. It never blocks typing.

import { useId, useState } from "react";
import { t } from "../l10n";
import { TopicChip } from "../topics/TopicChip";
import { WButton } from "../system";
import { topicNamed, topicsMatching, type Editor } from "./desk";
import { notesDesk, useDesk } from "./notes";

export function TopicLine({ editor }: { editor: Editor }) {
  const [choosing, setChoosing] = useState(false);
  const panel = useId();
  const { suggestion, topics } = editor;
  return (
    <div className="note-topics" role="group" aria-label={t("Topic")}>
      <div className="note-topic-line">
        <span className="section-label">{t("Topic")}</span>
        {topics.map((topic) => (
          <span key={topic.key} className="note-topic">
            <TopicChip topic={topic} />
            <WButton aria-label={`${t("Remove from topic")}: ${topic.name}`} onClick={() => void notesDesk.unfile(topic.key)}>
              {t("Remove from topic")}
            </WButton>
          </span>
        ))}
        {topics.length === 0 && suggestion ? (
          <>
            <span role="status">{t("Suggested: {topic}", { topic: suggestion.name })}</span>
            <WButton onClick={() => void notesDesk.file(suggestion.key)}>{t("File it")}</WButton>
          </>
        ) : null}
        {topics.length === 0 && !suggestion ? <span className="muted">{t("Unfiled")}</span> : null}
        <WButton aria-expanded={choosing} aria-controls={panel} onClick={() => setChoosing(!choosing)}>
          {t("Choose...")}
        </WButton>
        {topics.length === 0 && suggestion ? <WButton onClick={() => void notesDesk.leaveUnfiled()}>{t("Leave unfiled")}</WButton> : null}
      </div>
      <div id={panel} hidden={!choosing}>
        {choosing ? <Choose filed={topics.map((x) => x.key)} done={() => setChoosing(false)} /> : null}
      </div>
    </div>
  );
}

/** The topics, narrowed by what is typed, more than one allowed; last, a new topic with the typed words as its name. */
function Choose({ filed, done }: { filed: string[]; done: () => void }) {
  const { topics } = useDesk();
  const [typed, setTyped] = useState("");
  const [naming, setNaming] = useState(false);
  const taken = naming ? topicNamed(typed, topics) : null;
  const name = typed.trim();
  const create = () => {
    if (!name || taken) return;
    void notesDesk.createTopic(name);
    done();
  };
  return (
    <div className="note-choose">
      <input
        className="input"
        value={typed}
        aria-label={t("Topic name")}
        placeholder={t("Topic name")}
        autoFocus
        onChange={(e) => setTyped(e.target.value)}
        onKeyDown={(e) => {
          if (e.key === "Escape") {
            e.preventDefault();
            done();
          } else if (e.key === "Enter" && naming && !e.nativeEvent.isComposing) {
            e.preventDefault();
            create();
          }
        }}
      />
      {naming ? (
        taken ? (
          <div className="note-topic-line">
            <span role="status">{t("A topic named {topic} already exists.", { topic: taken.name })}</span>
            <WButton
              onClick={() => {
                void notesDesk.file(taken.key);
                done();
              }}
            >
              {t("Use that topic")}
            </WButton>
          </div>
        ) : (
          <WButton variant="primary" disabled={!name} onClick={create}>
            {t("Create topic")}
          </WButton>
        )
      ) : (
        <ul className="note-choices">
          {topicsMatching(typed, topics).map((topic) => {
            const on = filed.includes(topic.key);
            return (
              <li key={topic.key}>
                <label className="note-choice">
                  <input type="checkbox" checked={on} onChange={() => void (on ? notesDesk.unfile(topic.key) : notesDesk.file(topic.key))} />
                  {topic.name}
                </label>
              </li>
            );
          })}
          <li>
            <WButton onClick={() => setNaming(true)}>{t("New topic...")}</WButton>
          </li>
        </ul>
      )}
    </div>
  );
}
