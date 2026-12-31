// The Clients tab before any topic is named (issue 1403): what the person calls their work, today's work, and up to five topics to name.

import { useEffect, useRef, useState } from "react";
import { acceptTopicSuggestion, dismissTopicSuggestion, hotkeyStatus, topicSuggestions, type DayBlock } from "../../api";
import type { TopicSuggestionView } from "../../generated/types";
import { useL10n } from "../../l10n";
import { displayShortcut } from "../../settings/hotkeyModel";
import { WorkWordRows } from "../../settings/redesign/sections/topics/WorkWordRows";
import { WButton } from "../../system";
import { useStoredWorkWord } from "../../useWorkWord";

const WORK_SHOWN = 5;
const SUGGESTIONS_SHOWN = 5;

/** Today's meetings, then what Whimbrel saw on screen, each once. */
export function todayWork(meetings: string[], blocks: DayBlock[]): string[] {
  const titles = [...meetings, ...blocks.flatMap((b) => b.apps.flatMap((a) => a.items))].map((x) => x.trim());
  return [...new Set(titles.filter(Boolean))].slice(0, WORK_SHOWN);
}

/** Asked until a word is stored, here or by sync. Once asked it stays for this visit, so a word of the person's own can be typed. */
function WordQuestion() {
  const { t } = useL10n();
  const { stored, on } = useStoredWorkWord();
  const [asked, setAsked] = useState(false);
  const [hotkey, setHotkey] = useState<string | null>(null);
  const ask = asked || (on && stored != null && stored.word === "");
  useEffect(() => {
    if (ask) setAsked(true);
  }, [ask]);
  useEffect(() => {
    let live = true;
    hotkeyStatus().then(
      (s) => live && setHotkey(s.registered ? displayShortcut(s.shortcut) : null),
      () => {},
    );
    return () => {
      live = false;
    };
  }, []);
  if (!ask) return null;
  return (
    <div className="th-first-word">
      <WorkWordRows />
      {hotkey ? <p>{t("Ask about any window with {hotkey}.", { hotkey })}</p> : null}
    </div>
  );
}

export function FirstUse({
  work,
  workLoaded,
  onNamed,
  onStartRecording,
  startDisabled,
}: {
  work: string[];
  /** False until today's screen work was read, so "Nothing saved yet." is never said too early. */
  workLoaded: boolean;
  /** A topic was named: the list is read again. */
  onNamed: () => void;
  onStartRecording: () => void;
  startDisabled: boolean;
}) {
  const { t } = useL10n();
  const [suggested, setSuggested] = useState<TopicSuggestionView[] | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const heading = useRef<HTMLHeadingElement>(null);
  const line = useRef<HTMLParagraphElement>(null);
  const answered = useRef(false);
  // The pressed button is gone: the keyboard goes to the heading over the rest, or to the line at the top when none is left.
  useEffect(() => {
    if (!answered.current) return;
    answered.current = false;
    (heading.current ?? line.current)?.focus();
  }, [suggested]);
  useEffect(() => {
    let live = true;
    topicSuggestions().then(
      (s) => live && setSuggested(Array.isArray(s) ? s : []),
      () => live && setSuggested([]),
    );
    return () => {
      live = false;
    };
  }, []);
  const act = (s: TopicSuggestionView, done: Promise<unknown>, failed: string, named: boolean) => {
    setBusy(true);
    setError(null);
    done
      .then(
        () => {
          answered.current = true;
          setSuggested((all) => (all ?? []).filter((x) => x.topicId !== s.topicId));
          if (named) onNamed();
        },
        () => setError(failed),
      )
      .finally(() => setBusy(false));
  };
  const suggestions = (suggested ?? []).slice(0, SUGGESTIONS_SHOWN);
  const nothing = workLoaded && suggested != null && work.length === 0 && suggestions.length === 0;
  return (
    <section className="th-first">
      <WordQuestion />
      {error ? <p role="alert">{error}</p> : null}
      {nothing ? (
        <>
          <p ref={line} tabIndex={-1}>
            {t("Nothing saved yet.")}
          </p>
          <WButton disabled={startDisabled} onClick={onStartRecording}>
            {t("Start recording")}
          </WButton>
        </>
      ) : (
        <p ref={line} tabIndex={-1}>
          {t("Name what you work on and it shows here.")}
        </p>
      )}
      {work.length > 0 ? (
        <>
          <h2 className="th-clients-head">{t("Today")}</h2>
          <ul>
            {work.map((title) => (
              <li key={title}>{title}</li>
            ))}
          </ul>
        </>
      ) : null}
      {suggestions.length > 0 ? (
        <>
          <h2 ref={heading} tabIndex={-1} className="th-clients-head">
            {t("Suggested")}
          </h2>
          <ul>
            {suggestions.map((s) => (
              <li key={s.topicId}>
                <span>{s.name}</span>
                <WButton disabled={busy} aria-label={`${t("Name it")}: ${s.name}`} onClick={() => act(s, acceptTopicSuggestion(s.topicId, s.name), t("Could not add that topic."), true)}>
                  {t("Name it")}
                </WButton>
                <WButton variant="quiet" disabled={busy} aria-label={`${t("Not this")}: ${s.name}`} onClick={() => act(s, dismissTopicSuggestion(s.topicId), t("Could not dismiss that suggestion."), false)}>
                  {t("Not this")}
                </WButton>
              </li>
            ))}
          </ul>
        </>
      ) : null}
    </section>
  );
}
