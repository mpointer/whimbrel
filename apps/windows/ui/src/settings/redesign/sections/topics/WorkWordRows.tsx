import { useState } from "react";
import { describeError, isCommandError } from "../../../../errors";
import type { WorkWord as StoredWord } from "../../../../generated/types";
import { t } from "../../../../l10n";
import { WSettingsSelectRow, WSettingsTextRow } from "../../../../system";
import { saveWorkWord, useStoredWorkWord } from "../../../../useWorkWord";
import { CUSTOM_WORD, LISTED_WORDS, manyTitle } from "../../../../workWord";

/** "What do you call the work you track?": the listed words, then a word of the person's own, which asks for one and many.
 *  Nothing while the client threads switch is off. */
export function WorkWordRows() {
  const { stored, on } = useStoredWorkWord();
  const [error, setError] = useState<string | null>(null);
  if (!on) return null;
  const now: StoredWord = stored ?? { word: "", one: "", many: "" };
  // An unset word, or one this build does not know, shows as Clients.
  const shown = now.word === CUSTOM_WORD || (LISTED_WORDS as readonly string[]).includes(now.word) ? now.word : LISTED_WORDS[0];
  const save = (change: Partial<StoredWord>) =>
    saveWorkWord({ ...now, word: shown, ...change }).then(
      () => {
        setError(null);
        return true;
      },
      (e: unknown) => {
        setError(isCommandError(e) ? describeError(e) : String(e));
        return false;
      },
    );
  return (
    <>
      <WSettingsSelectRow
        label={t("What do you call the work you track?")}
        value={shown}
        options={[...LISTED_WORDS.map((word) => ({ value: word as string, label: manyTitle({ word, many: "" }) })), { value: CUSTOM_WORD, label: t("A word of your own") }]}
        onChange={(word) => void save({ word })}
        error={error ?? undefined}
      />
      {shown === CUSTOM_WORD ? (
        <>
          <WSettingsTextRow label={t("One")} value={now.one} onCommit={(one) => save({ one })} />
          <WSettingsTextRow label={t("Many")} value={now.many} onCommit={(many) => save({ many })} />
        </>
      ) : null}
    </>
  );
}
