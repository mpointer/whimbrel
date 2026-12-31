import { useEffect, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { approvalsCount, takePendingOpenMeeting, takePendingOpenTopic } from "./api";
import { RetentionNotice } from "./settings/RetentionNotice";
import { InstallCountsNotice } from "./settings/InstallCountsNotice";
import { UpdateBanner } from "./settings/UpdateBanner";
import { ArmNotice } from "./settings/ArmNotice";
import { SignInBanner } from "./settings/SignInBanner";
import { PlusAiPrompt } from "./settings/PlusAiPrompt";
import { bootstrapModels } from "./settings/modelBootstrap";
import { RedesignedSettings } from "./settings/redesign/RedesignedSettings";
import { DEFAULT_SECTION, toSection, type SettingsSectionId } from "./settings/settingsSections";
import { AutomationsView } from "./automations/AutomationsView";
import { MeetingsView } from "./meetings/MeetingsView";
import { TodayView } from "./today/TodayView";
import { DEFAULT_TAB, shownTab, tabs, type TabId } from "./tabs";
import { t } from "./l10n";
import { NotesView } from "./notes/NotesView";
import { newNote, startNotes, useNotesOn, useNotesRequest } from "./notes/notes";
import { TopicsView } from "./topics/TopicsView";
import { OPEN_TOPIC_EVENT } from "./topics/TopicChip";
import { useNoStore } from "./launch/noStore";
import { NoStoreBanner } from "./launch/NoStoreBanner";
import { RestoredLibraryBanner } from "./launch/RestoredLibraryBanner";
import { LibraryMissingBanner } from "./settings/LibraryMissingBanner";
import { RedesignedShell } from "./shell/redesign/RedesignedShell";
import { FindLibrary } from "./library/redesign/FindLibrary";
import { ConversationsView } from "./conversations/ConversationsView";
import { IntegrationsView } from "./integrations/IntegrationsView";
import { useConversationNav } from "./conversations/nav";
import "./decoration.css";

const newNoteHere = () => newNote();

export function App() {
  const [active, setActive] = useState<TabId>(DEFAULT_TAB);
  const noStore = useNoStore();
  // Bumped when retention windows are saved, so the first-run notice recounts against
  // the new windows: what it offers to delete is always what it is showing.
  const [retentionSaved, setRetentionSaved] = useState(0);
  // How many routine actions wait for approval, for the badge on the Automations tab. The tab itself
  // reports a new count whenever it changes; this keeps it fresh while another tab is showing.
  const [waiting, setWaiting] = useState(0);
  // Which Settings section shows: Status when the tab is chosen (the Mac's issue 595), or the one a
  // button elsewhere asked for.
  const [settingsSection, setSettingsSection] = useState<SettingsSectionId>(DEFAULT_SECTION);
  // The setting such a button asked for, so Settings opens the page that holds it (issue 1338).
  const [settingsAnchor, setSettingsAnchor] = useState<{ id: string; seq: number } | null>(null);
  const openSettings = (id: SettingsSectionId, anchor?: string) => {
    setSettingsSection(id);
    setSettingsAnchor((prev) => (anchor ? { id: anchor, seq: (prev?.seq ?? 0) + 1 } : null));
    setActive("settings");
  };
  const chooseTab = (id: TabId) => {
    if (id === "settings" && active !== "settings") {
      setSettingsSection(DEFAULT_SECTION);
      setSettingsAnchor(null);
    }
    setActive(id);
  };
  useEffect(() => {
    const look = () => approvalsCount().then(setWaiting, () => {});
    look();
    const timer = setInterval(look, 20_000);
    return () => clearInterval(timer);
  }, []);
  // A meeting a question alert asked to open (parity item a). Read on mount, because opening it may
  // have just created this window, and again whenever the alert pings an open window.
  const [openMeeting, setOpenMeeting] = useState<{ seq: number; meetingId: number | null } | null>(null);
  useEffect(() => {
    const take = () =>
      takePendingOpenMeeting().then((request) => {
        if (!request) return;
        setOpenMeeting((o) => ({ seq: (o?.seq ?? 0) + 1, meetingId: request.meetingId ?? null }));
        setActive("meetings");
      }, () => {});
    take();
    const unlisten = listen("open-meeting", take);
    return () => void unlisten.then((stop) => stop());
  }, []);
  // "Raise budget" and "Open AI settings" (provider budgets): Settings, at the section named. A payload may name a
  // setting after a "#" ("connectors#connectors.accounts"), and Settings opens the page that holds it (issue 1338).
  useEffect(() => {
    const unlisten = listen<string>("open-settings", (event) => {
      const [section, named] = String(event.payload).split("#");
      const id = toSection(section);
      // The budget alert sends "ai": open Model usage, where the budgets are (Usage and prompts).
      const anchor = named || (id === "ai" ? "ai.usage" : undefined);
      setSettingsSection(id);
      setSettingsAnchor((prev) => (anchor ? { id: anchor, seq: (prev?.seq ?? 0) + 1 } : null));
      setActive("settings");
    });
    return () => void unlisten.then((stop) => stop());
  }, []);
  // A question typed in the in-meeting window: Today, where the live screen is.
  useEffect(() => {
    const unlisten = listen("meeting-bar-ask-pending", () => setActive("today"));
    return () => void unlisten.then((stop) => stop());
  }, []);
  // A topic one of the ways in asked for (Today, a meeting, the prep brief, search, the tray).
  const [topicRequest, setTopicRequest] = useState<{ seq: number; topicId: number } | null>(null);
  const openTopic = (topicId: number) => {
    setTopicRequest((r) => ({ seq: (r?.seq ?? 0) + 1, topicId }));
    setActive("topics");
  };
  useEffect(() => {
    const unlisten = listen<number>(OPEN_TOPIC_EVENT, (event) => openTopic(event.payload));
    return () => void unlisten.then((stop) => stop());
  }, []);
  // A topic the tray popup asked for: read on mount (opening it may have just created this window)
  // and whenever the popup says one is waiting.
  useEffect(() => {
    const take = () =>
      takePendingOpenTopic().then((id) => {
        if (id != null) openTopic(id);
      }, () => {});
    take();
    const unlisten = listen("open-topic-pending", take);
    return () => void unlisten.then((stop) => stop());
  }, []);
  // Missing models download in the background, with no prompt (Release 1 item 1.1).
  useEffect(bootstrapModels, []);
  // Something asked for the Conversations section (Today's Continue, a meeting answer's Continue, a topic's Ask, Find opening a topic or meeting
  // conversation): show it.
  const conversationRequest = useConversationNav().request;
  useEffect(() => {
    if (conversationRequest > 0) setActive("conversations");
  }, [conversationRequest]);
  // Notes (issue 1402): off until they are finished on every system. A citation, New note or a note that could not be saved while the
  // window was closing asks for the page.
  useEffect(startNotes, []);
  const notesOn = useNotesOn();
  const notesRequest = useNotesRequest();
  useEffect(() => {
    if (notesRequest > 0) setActive("notes");
  }, [notesRequest]);
  const allTabs = tabs(notesOn);
  const tab = shownTab(allTabs, active);

  const content = (
    <>
      {noStore && <NoStoreBanner onOpenSettings={() => openSettings("capture")} />}
      <LibraryMissingBanner />
      <RestoredLibraryBanner />
      <UpdateBanner />
      <ArmNotice />
      <SignInBanner />
      <RetentionNotice key={retentionSaved} onChangeSettings={() => openSettings("capture", "capture.retention")} />
      <InstallCountsNotice />
      <PlusAiPrompt />
      {tab.id === "settings" ? (
        <RedesignedSettings
          section={settingsSection}
          onSection={setSettingsSection}
          anchor={settingsAnchor}
          onRetentionSaved={() => setRetentionSaved((n) => n + 1)}
          onOpenAutomations={() => setActive("automations")}
        />
      ) : tab.id === "today" ? (
        <TodayView
          onOpenSettings={() => openSettings("ai", "ai.provider")}
          onOpenSection={(target) =>
            target === "automations"
              ? setActive("automations")
              : target === "library"
                ? setActive("library")
                : // "Connect a calendar" opens the Google Calendar page (issue 1338).
                  openSettings(target, target === "connectors" ? "connectors.accounts" : undefined)
          }
        />
      ) : tab.id === "meetings" ? (
        <MeetingsView open={openMeeting} onOpenSettings={(anchor) => openSettings("ai", anchor)} />
      ) : tab.id === "notes" ? (
        <NotesView />
      ) : tab.id === "library" ? (
        <FindLibrary />
      ) : tab.id === "topics" ? (
        <TopicsView request={topicRequest} />
      ) : tab.id === "conversations" ? (
        <ConversationsView />
      ) : tab.id === "automations" ? (
        <AutomationsView onWaiting={setWaiting} />
      ) : tab.id === "integrations" ? (
        <IntegrationsView onOpenSettings={openSettings} />
      ) : (
        <div className="card empty-state">
          {tab.comingIn ? t("Coming in {milestone}.", { milestone: tab.comingIn }) : t("Nothing here yet — this tab fills in during M3.2.")}
        </div>
      )}
    </>
  );

  return (
    <RedesignedShell
      tabs={allTabs}
      active={tab.id}
      onChoose={chooseTab}
      waiting={waiting}
      onWhatIsCaptured={() => openSettings("capture")}
      onOpenStatus={() => openSettings("status")}
      onFind={() => setActive("library")}
      onNewNote={notesOn ? newNoteHere : undefined}
    >
      {content}
    </RedesignedShell>
  );
}
