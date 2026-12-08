// The feedback row at the foot of a finished note: "How is this summary?" with Good, Not good and Hide,
// or a short thanks once answered.
import { useL10n } from "../../l10n";
import { WButton } from "../../system";
import type { NoteFeedbackShown, NoteFollowUp, NoteRating } from "./noteFeedbackModel";

export function NoteFeedback({
  shown,
  onRate,
  onHide,
  followUp,
  onRegenerate,
  onChooseModel,
  onEmail,
}: {
  shown: NoteFeedbackShown;
  onRate: (rating: NoteRating) => void;
  onHide: () => void;
  /** What the line after an answer offers; without it the line is the thanks alone. */
  followUp?: NoteFollowUp | null;
  onRegenerate?: () => void;
  onChooseModel?: () => void;
  onEmail?: () => void;
}) {
  const { t } = useL10n();
  if (shown === null) return null;
  if (shown === "thanks") {
    const thanks = t("Thanks. Your answer stays on this PC.");
    if (!followUp) {
      return (
        <p className="th-fin-quiet th-fin-feedback" role="status">
          {thanks}
        </p>
      );
    }
    return (
      <div className="th-fin-feedback" role="status">
        <span className="th-fin-quiet">{thanks}</span>
        {followUp.regenerate ? (
          <WButton variant="secondary" onClick={onRegenerate}>
            {t("Regenerate summary")}
          </WButton>
        ) : null}
        {followUp.strongerModel ? (
          <>
            <span className="th-fin-quiet">{t("A stronger model usually writes better summaries.")}</span>
            <WButton variant="quiet" onClick={onChooseModel}>
              {t("Choose a model")}
            </WButton>
          </>
        ) : null}
        {followUp.email ? (
          <WButton variant="quiet" onClick={onEmail}>
            {t("Email us about this")}
          </WButton>
        ) : null}
        <WButton variant="quiet" onClick={onHide}>
          {t("Hide")}
        </WButton>
      </div>
    );
  }
  return (
    <div className="th-fin-feedback" role="group" aria-label={t("How is this summary?")}>
      <span className="th-fin-quiet">{t("How is this summary?")}</span>
      <WButton variant="secondary" onClick={() => onRate("good")}>
        {t("Good")}
      </WButton>
      <WButton variant="secondary" onClick={() => onRate("notGood")}>
        {t("Not good")}
      </WButton>
      <WButton variant="quiet" onClick={onHide}>
        {t("Hide")}
      </WButton>
    </div>
  );
}
