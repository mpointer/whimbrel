// "What leaves this PC" (issue 1349): the Mac's card, with each row's live state for this PC. Pure: the card reads the
// inputs with the existing commands. Every line has to be true for Windows, so the TypeSafe row says what TypeSafe does
// here (topics and steps), not the Mac's reply ranking, and it leaves out the calendar title check, which Windows never runs.

import { t } from "../../../../../l10n";

/** The facts the rows are built from. */
export interface LeavesInputs {
  /** Hosted providers with a key saved, by name ("Anthropic"), plus "Whimbrel AI" while it is the chosen provider and signed in. */
  hostedProviders: string[];
  /** The custom server is the chosen provider, set up, and not on this PC. */
  customServer?: boolean;
  /** That server is on the user's network and counts as local, so local-only mode sends to it. */
  customOnNetwork?: boolean;
  localOnly: boolean;
  syncOn: boolean;
  syncDevices: number;
  /** Google accounts connected for Gmail or Calendar, each once. */
  googleAccounts: string[];
  /** Whether the update check carries the install-count facts (the switch in General). */
  installCounts: boolean;
  /** A TypeSafe key is saved. */
  typesafeKey: boolean;
  typesafeTopics: boolean;
  typesafeSteps: boolean;
  /** Whimbrel AI's data terms while it is a hosted provider here. */
  whimbrelAiTerms?: string | null;
}

export type LeavesChannel = "providers" | "syncRelay" | "updateCheck" | "google" | "typesafe";

export interface LeavesRow {
  id: LeavesChannel;
  title: string;
  when: string;
  sees: string;
  state: string;
  /** The state as separate items (the Google addresses), so each one wraps as a whole. */
  items?: string[];
  /** Something is sent on this channel today. */
  active: boolean;
}

/** The privacy page's full list. */
export const PRIVACY_LEAVES_URL = "https://whimbrelapp.com/privacy/#leaves";

/** "Keys for A, B." for providers that use a key; Whimbrel AI has none (prepaid credit), so it has its own sentence. */
export function providerState(hosted: readonly string[]): string {
  const keyed = hosted.filter((p) => p !== "Whimbrel AI");
  const parts: string[] = [];
  if (keyed.length > 0) parts.push(t("Keys for {providers}.", { providers: keyed.join(", ") }));
  if (keyed.length !== hosted.length) parts.push(t("Whimbrel AI (prepaid credit)."));
  return parts.join(" ");
}

export function leavesRows(i: LeavesInputs): LeavesRow[] {
  const hostedOn = !i.localOnly && (i.hostedProviders.length > 0 || !!i.customServer);
  const typesafeOn = i.typesafeKey && !i.localOnly && (i.typesafeTopics || i.typesafeSteps);
  const typesafeState = !i.typesafeKey
    ? t("Off (the default).")
    : i.localOnly && (i.typesafeTopics || i.typesafeSteps)
      ? t("Local-only mode is on, so nothing is sent to TypeSafe.")
      : i.typesafeTopics && i.typesafeSteps
        ? t("On: topics and steps.")
        : i.typesafeTopics
          ? t("On: topics.")
          : i.typesafeSteps
            ? t("On: steps.")
            : t("Key saved. Topics and steps are off.");
  return [
    {
      id: "providers",
      title: t("AI providers"),
      when: t("When you ask a question, summarize a meeting, or run a routine with a hosted model."),
      sees: [
        t("The provider whose key you added receives the text needed for that request, under its own terms. Known secrets are redacted first."),
        hostedOn ? t("The text of the window you ask about is sent to the model you chose, as in Ask.") : null,
        i.customServer ? t("Your custom server receives the text needed for each request, at the address you entered.") : null,
        i.whimbrelAiTerms || null,
      ]
        .filter((s): s is string => !!s)
        .join(" "),
      state: i.localOnly && i.customOnNetwork
        ? t("Local-only mode: AI requests go only to this PC and your server on your network.")
        : i.localOnly
        ? t("Local-only mode: no AI requests leave this PC.")
        : !hostedOn
          ? t("No hosted keys. Only local models run.")
          : [providerState(i.hostedProviders), i.customServer ? t("Custom server.") : ""].filter(Boolean).join(" "),
      active: hostedOn || !!i.customOnNetwork,
    },
    {
      id: "syncRelay",
      title: t("Sync relay"),
      when: t("Continuously, while sync is on."),
      sees: t(
        "The relay stores encrypted data it cannot read. It can see your account email and identifier, each device's name, platform, public key and enrollment dates, the type and time of each synced item, and the names of synced settings fields. Never content, never keys.",
      ),
      state: i.syncOn ? t("On, {count} device(s).", { count: i.syncDevices }) : t("Off."),
      active: i.syncOn,
    },
    {
      id: "updateCheck",
      title: t("Update check"),
      when: t("When the app starts, then once a day."),
      sees: [
        t("A random identifier that changes every week, the platform and the app version, so we can count installs. It is not linked to you, your account or your devices."),
        i.installCounts
          ? t(
              "The update check also says which week you installed Whimbrel, roughly how long ago, and whether you have recorded a meeting, so we can tell whether new people get started. It sends nothing about the meeting. You can turn this off in Settings.",
            )
          : null,
      ]
        .filter((s): s is string => !!s)
        .join(" "),
      state: i.installCounts ? t("Always on.") : t("Always on. It carries nothing about you."),
      active: true,
    },
    {
      id: "google",
      title: t("Google"),
      when: t("When a Google account is connected."),
      sees: t("Google sees the app reading your Gmail and Calendar. The data is stored in your library on this PC. It is only sent on to us if you turn on a feature listed on this page."),
      state: i.googleAccounts.length === 0 ? t("No account connected.") : i.googleAccounts.join(", "),
      items: i.googleAccounts.length === 0 ? undefined : [...i.googleAccounts],
      active: i.googleAccounts.length > 0,
    },
    {
      id: "typesafe",
      title: t("TypeSafe"),
      when: t("When a TypeSafe key is saved and a TypeSafe feature is on."),
      sees: t(
        "TypeSafe receives short excerpts of meetings and screen activity to sort them into topics and find steps. Gmail and Google Calendar items wait until TypeSafe confirms it doesn't train on them.",
      ),
      state: typesafeState,
      active: typesafeOn,
    },
  ];
}
