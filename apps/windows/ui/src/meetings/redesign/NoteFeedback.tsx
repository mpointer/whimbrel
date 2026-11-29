// The feedback row at the foot of a finished note: "How are these notes?" with Good, Not good and Hide,
// or a short thanks once answered.
import { useL10n } from "../../l10n";
import { WButton } from "../../system";
import type { NoteFeedbackShown, NoteRating } from "./noteFeedbackModel";

export function NoteFeedback({ shown, onRate, onHide }: { shown: NoteFeedbackShown; onRate: (rating: NoteRating) => void; onHide: () => void }) {
  const { t } = useL10n();
  if (shown === null) return null;
  if (shown === "thanks") {
    return (
      <p className="th-fin-quiet th-fin-feedback" role="status">
        {t("Thanks. Your answer stays on this PC.")}
      </p>
    );
  }
  return (
    <div className="th-fin-feedback" role="group" aria-label={t("How are these notes?")}>
      <span className="th-fin-quiet">{t("How are these notes?")}</span>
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
