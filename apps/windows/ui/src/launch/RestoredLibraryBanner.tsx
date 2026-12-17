// The banner at the top of the app after a restore over an existing library: Keep this library, Go back to what I had
// (backups phase 3, task c4b). Core's swap marker is the truth; this reads it and sends the person's choice.

import { useCallback, useEffect, useState } from "react";
import { restoredLibraryDo, restoredLibraryView } from "../api";
import type { BannerAction, BannerView } from "../generated/types";
import { useL10n } from "../l10n";
import { WBanner, WButton } from "../system";
import { bannerBody, type BannerButtonId } from "./restoredBannerModel";

const ACTION: Partial<Record<BannerButtonId, BannerAction>> = {
  confirmKeep: { kind: "keep" },
  confirmStartFresh: { kind: "startFresh" },
  goBack: { kind: "goBack" },
  restart: { kind: "restart" },
  dismiss: { kind: "dismiss" },
};

export function RestoredLibraryBanner() {
  const { locale } = useL10n();
  const [view, setView] = useState<BannerView | null>(null);
  const [confirming, setConfirming] = useState(false);
  const [busy, setBusy] = useState(false);
  const [confirmingStartFresh, setConfirmingStartFresh] = useState(false);
  const [startingFresh, setStartingFresh] = useState(false);

  useEffect(() => {
    let alive = true;
    restoredLibraryView().then(
      (v) => alive && setView(v),
      () => {},
    );
    return () => {
      alive = false;
    };
  }, []);

  const press = useCallback(async (id: BannerButtonId) => {
    if (id === "keep") return setConfirming(true);
    if (id === "cancelKeep") return setConfirming(false);
    if (id === "startFresh") return setConfirmingStartFresh(true);
    if (id === "cancelStartFresh") return setConfirmingStartFresh(false);
    const action = ACTION[id];
    if (!action) return;
    setBusy(true);
    if (id === "confirmStartFresh") {
      // The banner goes back to the choice, with "Starting fresh…" and its buttons off, while the server works.
      setConfirmingStartFresh(false);
      setStartingFresh(true);
    }
    try {
      setView(await restoredLibraryDo(action));
    } catch {
      setView((v) => (v ? { ...v, failed: true } : v));
    } finally {
      setConfirming(false);
      setStartingFresh(false);
      setBusy(false);
    }
  }, []);

  const body = bannerBody(view, { confirming, busy, locale, confirmingStartFresh, startingFresh });
  if (!body) return null;
  return (
    <WBanner
      label={body.label}
      tone={body.tone}
      title={body.title}
      actions={body.buttons.map((b) => (
        <WButton key={b.id} variant={b.primary ? "primary" : "secondary"} disabled={b.disabled} onClick={() => void press(b.id)}>
          {b.label}
        </WButton>
      ))}
    >
      <p>{body.text}</p>
      {body.note ? <p className="muted small">{body.note}</p> : null}
    </WBanner>
  );
}
