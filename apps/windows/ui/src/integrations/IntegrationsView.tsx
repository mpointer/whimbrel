// The Integrations tab (P2 item 7): an intro, a search field, chips, and a tile per integration. Connect for Gmail and Google Calendar
// runs the same sign-in Settings → Connectors runs; Manage and Set up open the Settings section where it is changed.
import { useCallback, useEffect, useState } from "react";
import { calendarAccounts, calendarConnect, gmailAccounts, gmailConnect, googleClientStatus, mcpServerState, vaultSettings } from "../api";
import { describeError, isCommandError } from "../errors";
import { useL10n } from "../l10n";
import type { SettingsSectionId } from "../settings/settingsSections";
import { WButton, WIcon, WNoticeBox, WStatusChip } from "../system";
import { FILTERS, filterLabel, integrations, shown, type Integration, type IntegrationFilter, type IntegrationSource, type IntegrationsInput } from "./integrationsModel";
import "./integrations.css";

export function IntegrationsView({ onOpenSettings }: { onOpenSettings: (section: SettingsSectionId) => void }) {
  const { t } = useL10n();
  const [input, setInput] = useState<IntegrationsInput>({ calendar: null, gmail: null, mcp: null, vault: null, ownClient: false, failed: [] });
  const [filter, setFilter] = useState<IntegrationFilter>("all");
  const [query, setQuery] = useState("");
  const [busy, setBusy] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);

  const load = useCallback(() => {
    // Each read sets its own tile. A failure marks it unknown (Try again), never "no accounts", which would offer Connect
    // for an account that may be connected. A refresh keeps the last answer until the new one comes.
    const read = <K extends IntegrationSource>(source: K, call: () => Promise<IntegrationsInput[K]>) =>
      call().then(
        (value) => setInput((s) => ({ ...s, [source]: value, failed: (s.failed ?? []).filter((f) => f !== source) })),
        () => setInput((s) => ({ ...s, failed: [...(s.failed ?? []).filter((f) => f !== source), source] })),
      );
    read("calendar", calendarAccounts);
    read("gmail", gmailAccounts);
    read("mcp", mcpServerState);
    read("vault", vaultSettings);
    googleClientStatus().then((c) => setInput((s) => ({ ...s, ownClient: c.clientId != null })), () => {});
  }, []);
  useEffect(() => {
    load();
    window.addEventListener("focus", load);
    return () => window.removeEventListener("focus", load);
  }, [load]);

  const connect = (item: Integration) => {
    const signIn = item.id === "gmail" ? gmailConnect : item.id === "googleCalendar" ? calendarConnect : null;
    if (!signIn) return onOpenSettings(item.id === "obsidian" ? "capture" : "connectors");
    setBusy(item.id);
    setError(null);
    signIn()
      .then(load, (e: unknown) => setError(isCommandError(e) ? describeError(e) : String(e)))
      .finally(() => setBusy(null));
  };
  const manage = (item: Integration) => onOpenSettings(item.id === "obsidian" ? "capture" : "connectors");

  const list = shown(integrations(input), filter, query);
  return (
    <div className="ig">
      <p className="ig-intro">{t("Connect the tools Whimbrel reads from and works with. Each one shows whether it is connected.")}</p>
      <input type="search" className="ig-search" value={query} onChange={(e) => setQuery(e.target.value)} aria-label={t("Search integrations")} placeholder={t("Search integrations")} />
      <div className="ig-chips" role="group" aria-label={t("Integrations")}>
        {FILTERS.map((f) => (
          <button key={f} type="button" className={f === filter ? "ig-chip ig-chip--on" : "ig-chip"} aria-pressed={f === filter} onClick={() => setFilter(f)}>
            {filterLabel(f)}
          </button>
        ))}
      </div>
      {error ? <WNoticeBox tone="error">{error}</WNoticeBox> : null}
      {list.length === 0 ? (
        <p className="ig-empty">{t("No integration matches.")}</p>
      ) : (
        <ul className="ig-grid">
          {list.map((item) => (
            <li key={item.id} className="ig-tile" aria-label={item.name}>
              <div className="ig-head">
                <span className="ig-icon" aria-hidden="true">
                  <WIcon name={item.icon} />
                </span>
                <b className="ig-name">{item.name}</b>
                {item.state.kind === "connected" ? <WStatusChip tone="good">{t("Connected")}</WStatusChip> : null}
                {item.state.kind === "on" ? <WStatusChip tone="good">{t("On")}</WStatusChip> : null}
                {item.state.kind === "needsAttention" ? <WStatusChip tone="warning">{item.state.why}</WStatusChip> : null}
                {item.state.kind === "comingSoon" ? <WStatusChip tone="neutral">{t("Coming soon")}</WStatusChip> : null}
                {item.state.kind === "unavailable" ? <WStatusChip tone="neutral">{item.state.why}</WStatusChip> : null}
                {item.state.kind === "checking" ? <WStatusChip tone="neutral">{t("Checking…")}</WStatusChip> : null}
                {item.state.kind === "unknown" ? <WStatusChip tone="warning">{t("Couldn't check")}</WStatusChip> : null}
              </div>
              {item.detail ? <p className="ig-detail">{item.detail}</p> : null}
              {item.state.kind === "connected" ? (
                <div className="ig-foot">
                  {item.state.detail ? <span className="ig-account">{item.state.detail}</span> : <span />}
                  <WButton variant="quiet" onClick={() => manage(item)}>
                    {t("Manage")}
                  </WButton>
                </div>
              ) : item.state.kind === "on" ? (
                <WButton variant="quiet" onClick={() => manage(item)}>
                  {t("Manage")}
                </WButton>
              ) : item.state.kind === "needsAttention" ? (
                <WButton onClick={() => manage(item)}>{t("Manage")}</WButton>
              ) : item.state.kind === "available" ? (
                <WButton variant="primary" disabled={busy === item.id} onClick={() => connect(item)}>
                  {busy === item.id ? t("Connecting") : item.connectLabel}
                </WButton>
              ) : item.state.kind === "unknown" ? (
                <WButton onClick={load}>{t("Try again")}</WButton>
              ) : null}
              {item.note ? <p className="ig-note">{item.note}</p> : null}
            </li>
          ))}
        </ul>
      )}
    </div>
  );
}
