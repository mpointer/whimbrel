import { useEffect, useState } from "react";
import { ackInstallCountsNotice, generalSettings, setInstallCounts } from "../api";
import { t } from "../l10n";
import { WBanner, WButton, WSettingsToggleRow } from "../system";

/** The first-run mention of install counts, with the switch. Nothing beyond the weekly id is sent until OK. */
export function InstallCountsNotice() {
  const [on, setOn] = useState<boolean | null>(null);

  useEffect(() => {
    generalSettings().then((s) => s?.installCountsNotice && setOn(s.installCounts), () => {});
  }, []);

  if (on === null) return null;
  return (
    <WBanner
      label={t("Send anonymous install counts")}
      actions={
        <WButton variant="primary" onClick={() => ackInstallCountsNotice().then(() => setOn(null), () => {})}>
          {t("OK")}
        </WButton>
      }
    >
      <WSettingsToggleRow
        kind="checkbox"
        label={t("Send anonymous install counts")}
        checked={on}
        onToggle={(enabled: boolean) => setInstallCounts(enabled).then((s) => setOn(s.installCounts), () => {})}
      />
      <p>
        {t(
          "The update check also says which week you installed Whimbrel, roughly how long ago, and whether you have recorded a meeting, so we can tell whether new people get started. It sends nothing about the meeting. You can turn this off in Settings.",
        )}
      </p>
    </WBanner>
  );
}
