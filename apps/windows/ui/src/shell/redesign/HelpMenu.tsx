// Help at the foot of the sidebar (issue 1403), with the client threads switch on: what the tray's menu also offers.

import { useRef, useState, type KeyboardEvent } from "react";
import { openExternal, sendFeedback } from "../../api";
import { describeError, isCommandError } from "../../errors";
import { t } from "../../l10n";
import { DISCORD_URL } from "../../settings/AboutCard";
import { useTellAFriend } from "../../share/tellAFriend";
import { WIcon } from "../../system";
import { useClientThreadsEnabled } from "../../today/redesign/ClientThreads";

const message = (e: unknown): string => (isCommandError(e) ? describeError(e) : String(e));

export function HelpMenu() {
  const on = useClientThreadsEnabled();
  const share = useTellAFriend();
  const [open, setOpen] = useState(false);
  const [sending, setSending] = useState(false);
  /** What became of the last choice: where the diagnostics file is, or what went wrong. */
  const [note, setNote] = useState<string | null>(null);
  const button = useRef<HTMLButtonElement>(null);
  if (!on) return null;
  const close = () => {
    setOpen(false);
    button.current?.focus();
  };
  const feedback = () => {
    close();
    setNote(null);
    setSending(true);
    sendFeedback()
      .then(
        (r) =>
          setNote(r.bundlePath ? t("Saved {file}. Attach it to the email.", { file: r.bundlePath }) : r.bundleError ? t("Couldn't save the diagnostics file: {error}", { error: r.bundleError }) : null),
        (e: unknown) => setNote(message(e)),
      )
      .finally(() => setSending(false));
  };
  const discord = () => {
    close();
    setNote(null);
    openExternal(DISCORD_URL).catch((e: unknown) => setNote(message(e)));
  };
  const keys = (e: KeyboardEvent<HTMLDivElement>) => {
    if (e.key === "Escape") {
      e.stopPropagation();
      close();
      return;
    }
    const items = [...e.currentTarget.querySelectorAll<HTMLButtonElement>('[role="menuitem"]')];
    const at = items.indexOf(document.activeElement as HTMLButtonElement);
    const next = e.key === "ArrowDown" ? (at + 1) % items.length : e.key === "ArrowUp" ? (at - 1 + items.length) % items.length : e.key === "Home" ? 0 : e.key === "End" ? items.length - 1 : -1;
    if (next < 0) return;
    e.preventDefault();
    items[next].focus();
  };
  return (
    <div className="w-help" onBlur={(e) => !e.currentTarget.contains(e.relatedTarget) && setOpen(false)}>
      {open ? (
        <div className="w-help-menu" role="menu" aria-label={t("Help")} onKeyDown={keys}>
          <button type="button" role="menuitem" autoFocus disabled={sending} onClick={feedback}>
            {t("Send Feedback…")}
          </button>
          <button type="button" role="menuitem" onClick={discord}>
            {t("Join the Whimbrel Discord…")}
          </button>
          {/* Stays open, so "Copied" shows where it was pressed. */}
          <button type="button" role="menuitem" onClick={share.copy}>
            {share.copied ? t("Copied") : t("Tell a friend")}
          </button>
        </div>
      ) : null}
      <button ref={button} type="button" className="w-sidebar-item" aria-haspopup="menu" aria-expanded={open} onClick={() => setOpen(!open)}>
        <WIcon name="help" />
        <span className="w-sidebar-label">{t("Help")}</span>
      </button>
      {sending ? <p role="status">{t("Preparing…")}</p> : null}
      {note ? <p role="status">{note}</p> : null}
      {share.failed ? <p role="alert">{t("Could not copy. Try again.")}</p> : null}
      <span className="w-visually-hidden" role="status">
        {share.copied ? t("Copied") : ""}
      </span>
    </div>
  );
}
