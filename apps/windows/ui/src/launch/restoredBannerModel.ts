// What the banner after a restore over an existing library says and offers (backups phase 3, task c4b): the Windows
// port of the Mac's `RestoredLibraryCopy` and `RestoredLibraryBannerModel` words. Pure, so each rule is a test. The shell
// holds the state (core's swap marker); this file only turns the view it sends into text and buttons.

import type { BannerView } from "../generated/types";
import { t } from "../l10n";

export const bannerCopy = {
  paused: () => t("Paused"),
  banner: (date: string) =>
    t(
      "Syncing is paused. Edits you make now stay on this computer and sync after you keep this library. Items you deleted before the restore stay deleted. Choose by {date} or Whimbrel keeps this library.",
      { date },
    ),
  keep: () => t("Keep this library"),
  goBack: () => t("Go back to what I had"),
  keepConfirm: () => t("Keep this library? You will not be able to go back to what you had."),
  keepButton: () => t("Keep"),
  cancel: () => t("Cancel"),
  removed: (date: string) => t("Your old library was removed on {date}.", { date }),
  goBackReady: () => t("Your earlier library is ready. Restart Whimbrel to switch back."),
  restartNow: () => t("Restart now"),
  recordingBlocksRestart: () => t("Finish the recording to restart."),
  switchFailed: () => t("Whimbrel couldn't switch to the restored library. Your library is unchanged. Restart to try again."),
  continue: () => t("Continue"),
  didNotWork: () => t("That did not work. Try again."),
};

export type BannerButtonId = "keep" | "confirmKeep" | "cancelKeep" | "goBack" | "restart" | "dismiss";

export interface BannerButton {
  id: BannerButtonId;
  label: string;
  primary?: boolean;
  disabled?: boolean;
}

export interface BannerBody {
  tone: "info" | "warning";
  /** What a screen reader calls the banner. */
  label: string;
  title?: string;
  text: string;
  /** A second, quieter line (why a button is off, or that the last action did not work). */
  note?: string;
  buttons: BannerButton[];
}

/** The day as "5 Jan", the Mac's `.day().month(.abbreviated)`. */
export function dayText(ms: number, locale: string): string {
  return new Intl.DateTimeFormat(locale, { day: "numeric", month: "short" }).format(ms);
}

/** The banner for a view, or null when there is nothing to say. `confirming` is the "Keep this library?" question;
 *  `busy` is an action in flight (its buttons are off). */
export function bannerBody(view: BannerView | null, o: { confirming: boolean; busy: boolean; locale: string }): BannerBody | null {
  if (!view) return null;
  const note = view.failed ? bannerCopy.didNotWork() : undefined;
  const s = view.shown;
  switch (s.kind) {
    case "none":
      return null;
    case "choose":
      if (o.confirming) {
        return {
          tone: "warning",
          label: bannerCopy.paused(),
          text: bannerCopy.keepConfirm(),
          note,
          buttons: [
            { id: "cancelKeep", label: bannerCopy.cancel(), disabled: o.busy },
            { id: "confirmKeep", label: bannerCopy.keepButton(), primary: true, disabled: o.busy },
          ],
        };
      }
      return {
        tone: "warning",
        label: bannerCopy.paused(),
        title: bannerCopy.paused(),
        text: bannerCopy.banner(dayText(s.untilMs, o.locale)),
        note,
        buttons: [
          { id: "goBack", label: bannerCopy.goBack(), disabled: o.busy },
          { id: "keep", label: bannerCopy.keep(), primary: true, disabled: o.busy },
        ],
      };
    case "restartToGoBack":
      return {
        tone: "info",
        label: bannerCopy.goBackReady(),
        text: bannerCopy.goBackReady(),
        note: view.recording ? bannerCopy.recordingBlocksRestart() : note,
        buttons: [{ id: "restart", label: bannerCopy.restartNow(), primary: true, disabled: o.busy || view.recording }],
      };
    case "removed":
      return {
        tone: "info",
        label: bannerCopy.removed(dayText(s.onMs, o.locale)),
        text: bannerCopy.removed(dayText(s.onMs, o.locale)),
        note,
        buttons: [{ id: "dismiss", label: bannerCopy.continue(), primary: true, disabled: o.busy }],
      };
    case "failed":
      return {
        tone: "warning",
        label: bannerCopy.switchFailed(),
        text: bannerCopy.switchFailed(),
        note,
        buttons: [{ id: "dismiss", label: bannerCopy.continue(), primary: true, disabled: o.busy }],
      };
  }
}
