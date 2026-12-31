import { useEffect, useState } from "react";
import { customServerCheck, setCustomServerKey } from "../../../../api";
import type { AiSettings, ServerCheckView } from "../../../../generated/types";
import { t } from "../../../../l10n";
import { WButton, WNoticeBox, WSettingsCard, WSettingsControlRow, WSettingsNote, WSettingsSecretRow, WSettingsSelectRow, WSettingsTextRow, WSettingsToggleRow } from "../../../../system";
import { modelOptions } from "../../../aiModel";
import { checkLine, contextTokensFrom, customSetUp, problemLine, sendsUnencrypted } from "../../../customServer";
import { aiMessage, type Ai } from "./useAi";

/** The user's own server (issue 1480): its address, model and optional key, all kept on this PC, and what is sent to it. */
export function AiCustomServerCard({ ai, settings }: { ai: Ai; settings: AiSettings }) {
  const routing = settings.routing;
  const [check, setCheck] = useState<ServerCheckView | null>(null);
  const [checking, setChecking] = useState(false);
  const [busy, setBusy] = useState(false);
  const [keyError, setKeyError] = useState<string | null>(null);
  const address = routing.customBaseUrl;
  const model = routing.customModel;
  const inUse = routing.preferredProvider === "custom";
  // What an earlier check said is about the earlier address.
  useEffect(() => setCheck(null), [address]);

  const runCheck = () => {
    setChecking(true);
    setCheck(null);
    customServerCheck()
      .then(setCheck, (e: unknown) => ai.setError(aiMessage(e)))
      .finally(() => setChecking(false));
  };
  const saveModel = (value: string) => {
    const v = value.trim();
    if (v !== model) ai.saveRouting({ ...routing, customModel: v });
  };
  const saveKey = (key: string | null): Promise<boolean> => {
    setBusy(true);
    setKeyError(null);
    return setCustomServerKey(key)
      .then(
        (customServerKey) => {
          ai.setSettings((s) => s && { ...s, customServerKey });
          setCheck(null);
          return true;
        },
        (e: unknown) => {
          setKeyError(aiMessage(e));
          return false;
        },
      )
      .finally(() => setBusy(false));
  };

  const models = check?.models ?? [];
  return (
    <WSettingsCard
      id="ai.customServer"
      title={t("Custom server")}
      headingLevel={3}
      description={t("Use any model server that works like the OpenAI API, on this PC or elsewhere. The address, model and key stay on this PC.")}
    >
      <WSettingsNote>
        {t(
          "Whimbrel sends this server what you ask and the text needed to answer it. That includes text from Gmail and Google Calendar when the server is on this PC, a private network address or Tailscale. For a public address or an Ollama cloud model, that text is left out unless you allow it below.",
        )}
      </WSettingsNote>
      <WSettingsTextRow
        label={t("Server address")}
        placeholder="http://localhost:8080"
        mono
        value={address}
        onCommit={(v) => ai.saveRouting({ ...routing, customBaseUrl: v.trim() })}
      />
      {sendsUnencrypted(address) && (
        <WSettingsNote>{t("This address uses http, so the text isn't encrypted on its way there, unless it goes over Tailscale, which encrypts it.")}</WSettingsNote>
      )}
      <WSettingsSecretRow
        label={t("Server key (optional)")}
        saved={!!settings.customServerKey}
        onSave={saveKey}
        onRemove={() => void saveKey(null)}
        removeQuestion={t("Remove the custom server's key from this PC?")}
        placeholder={t("Paste key")}
        busy={busy}
        error={keyError}
      />
      <WSettingsControlRow label={t("Check the server")} description={check ? checkLine(check) || undefined : undefined} error={check?.problem ? problemLine(check.problem) : null}>
        <WButton disabled={checking || !address.trim()} onClick={runCheck}>
          {checking ? t("Checking…") : t("Check")}
        </WButton>
      </WSettingsControlRow>
      {models.length > 0 ? (
        <WSettingsSelectRow
          label={t("Server model")}
          value={model}
          options={[...(model ? [] : [{ value: "", label: t("Not picked") }]), ...modelOptions(models, model).map((m) => ({ value: m, label: m }))]}
          onChange={saveModel}
        />
      ) : (
        <WSettingsTextRow label={t("Server model")} mono value={model} onCommit={saveModel} />
      )}
      <WSettingsTextRow
        label={t("Context window (tokens)")}
        description={t("Leave empty to use what the server reports. Whimbrel uses a small context if neither is known.")}
        placeholder="131072"
        mono
        value={routing.customContextTokens ? String(routing.customContextTokens) : ""}
        validate={(v) => (contextTokensFrom(v) === undefined ? t("Enter a whole number.") : null)}
        onCommit={(v) => {
          const tokens = contextTokensFrom(v);
          if (tokens !== undefined && tokens !== (routing.customContextTokens ?? null)) ai.saveRouting({ ...routing, customContextTokens: tokens });
        }}
      />
      <WSettingsToggleRow
        label={t("Treat servers on my network as local")}
        description={t("On: a server on your private network or Tailscale can answer in Local-only mode and for excluded clients. Its text still leaves this PC for that server. Off: only a server on this PC can. An Ollama cloud model never counts.")}
        checked={routing.lanServerIsLocal}
        onToggle={(v) => ai.saveRouting({ ...routing, lanServerIsLocal: v })}
      />
      <WSettingsToggleRow
        label={t("Allow Gmail and Calendar text with a public server or a cloud model")}
        description={t("This is the same setting as the one for Ollama cloud models.")}
        checked={routing.remoteOllamaGoogleData}
        onToggle={(v) => ai.saveRouting({ ...routing, remoteOllamaGoogleData: v })}
      />
      {customSetUp(routing) &&
        (inUse ? (
          <WNoticeBox>{t("Whimbrel uses this server first.")}</WNoticeBox>
        ) : (
          <WSettingsControlRow label={t("Preferred provider")} description={t("Whimbrel doesn't use this server yet.")}>
            <WButton variant="primary" onClick={() => ai.saveRouting({ ...routing, preferredProvider: "custom" })}>
              {t("Use this server")}
            </WButton>
          </WSettingsControlRow>
        ))}
    </WSettingsCard>
  );
}
