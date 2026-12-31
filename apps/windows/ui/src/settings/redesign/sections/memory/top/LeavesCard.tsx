// "What leaves this PC" (issue 1349), on the first page of Memory & Privacy beside Memory and Never captured: a privacy
// card, so never behind a click. Each row says when a channel sends, what the other side can see, and this PC's state.
// The facts are read with the commands the other cards use; a read that fails leaves that fact at its quiet default
// and the card says it could not read everything.

import { useEffect, useState } from "react";
import {
  aiSettings,
  calendarAccounts,
  generalSettings,
  gmailAccounts,
  openExternal,
  syncDevices,
  syncStatus,
  topicSortState,
  topicStepsState, customServerOnNetwork,
  whimbrelAiStatus,
} from "../../../../../api";
import { useL10n } from "../../../../../l10n";
import { WSettingsCard, WSettingsControlRow, WSettingsLinkRow, WSettingsNote } from "../../../../../system";
import { customOnThisPc, customSetUp } from "../../../../customServer";
import { leavesRows, PRIVACY_LEAVES_URL, type LeavesInputs } from "./leavesModel";
import "./memtop.css";

const PROVIDER_NAMES: Record<string, string> = { anthropic: "Anthropic", openai: "OpenAI", google: "Google", openrouter: "OpenRouter" };

/** Reads every fact; `partial` is true when any read failed. */
export async function readLeavesInputs(): Promise<{ inputs: LeavesInputs; partial: boolean }> {
  let partial = false;
  const read = <T,>(p: Promise<T>): Promise<T | null> =>
    p.then(
      (v) => v,
      () => {
        partial = true;
        return null;
      },
    );
  const [ai, whimbrel, sync, general, calendar, gmail, sort, steps] = await Promise.all([
    read(aiSettings()),
    read(whimbrelAiStatus()),
    read(syncStatus()),
    read(generalSettings()),
    read(calendarAccounts()),
    read(gmailAccounts()),
    read(topicSortState()),
    read(topicStepsState()),
  ]);
  const onNetwork = ai?.routing.preferredProvider === "custom" && !!(await read(customServerOnNetwork()));
  // The device list is asked for only while sync is on; signed out, there is none to read.
  const syncOn = sync?.state === "ready";
  const devices = syncOn ? await read(syncDevices()) : [];
  const hosted = (ai?.keys ?? []).filter((k) => k.masked && PROVIDER_NAMES[k.provider]).map((k) => PROVIDER_NAMES[k.provider]);
  const whimbrelAi = ai?.routing.preferredProvider === "whimbrel" && !!whimbrel?.signedIn;
  if (whimbrelAi) hosted.push("Whimbrel AI");
  const google = [...new Set([...(gmail?.accounts ?? []).map((a) => a.email), ...(calendar?.emails ?? [])])].sort();
  return {
    partial,
    inputs: {
      hostedProviders: hosted,
      customServer: !!ai && ai.routing.preferredProvider === "custom" && customSetUp(ai.routing) && !customOnThisPc(ai.routing),
      customOnNetwork: onNetwork,
      localOnly: !!ai?.routing.localOnly,
      syncOn,
      syncDevices: (devices ?? []).filter((d) => d.status !== "revoked").length,
      googleAccounts: google,
      installCounts: !!general?.installCounts,
      typesafeKey: !!sort?.key || !!steps?.hasKey,
      typesafeTopics: !!sort?.enabled,
      typesafeSteps: !!steps?.enabled,
      whimbrelAiTerms: whimbrelAi ? (ai?.providers.find((p) => p.id === "whimbrel")?.dataTerms?.text ?? null) : null,
    },
  };
}

export function LeavesCard() {
  const { t } = useL10n();
  const [read, setRead] = useState<{ inputs: LeavesInputs; partial: boolean } | null>(null);
  useEffect(() => {
    let alive = true;
    const load = () => void readLeavesInputs().then((r) => alive && setRead(r));
    load();
    // A key, an account or sync can change in another part of Settings: read again when the window comes back.
    window.addEventListener("focus", load);
    return () => {
      alive = false;
      window.removeEventListener("focus", load);
    };
  }, []);
  if (!read) return <WSettingsCard id="capture.leaves" headingLevel={3} title={t("What leaves this PC")} loading />;
  return (
    <WSettingsCard id="capture.leaves" headingLevel={3} title={t("What leaves this PC")}>
      {leavesRows(read.inputs).map((row) => (
        <WSettingsControlRow key={row.id} label={row.title} description={`${row.when} ${row.sees}`}>
          {row.items ? (
            <ul className={row.active ? "rs-leaves-state rs-leaves-list rs-leaves-active" : "rs-leaves-state rs-leaves-list"}>
              {row.items.map((item) => (
                <li key={item}>{item}</li>
              ))}
            </ul>
          ) : (
            <span className={row.active ? "rs-leaves-state rs-leaves-active" : "rs-leaves-state"}>{row.state}</span>
          )}
        </WSettingsControlRow>
      ))}
      {read.partial && <WSettingsNote>{t("Some of these states could not be read just now. Open this page again to try again.")}</WSettingsNote>}
      <WSettingsLinkRow
        kind="external"
        label={t("Privacy page")}
        linkText={t("Read the full list")}
        href={PRIVACY_LEAVES_URL}
        onPress={() => void openExternal(PRIVACY_LEAVES_URL).catch(() => {})}
      />
    </WSettingsCard>
  );
}
