import { useEffect } from "react";
import { t } from "../../../l10n";
import { meetingModelsDownload } from "../../meetingModelsDownload";
import { meetingModelsState } from "../../meetingModels";
import { SectionPageList } from "../PageList";
import type { SectionProps } from "../types";
import { MeetingModelsCardRedesign } from "./meetings/MeetingModelsCardRedesign";
import { MeetingsCardRedesign, RecordingNoticeCard } from "./meetings/MeetingsCardRedesign";

/** Meetings. The first page is the recording notice and consent reminder, full size. Then the pages: calls and
 *  recording, alerts and voices, and the transcription and speaker models (issue 1338). */
export function MeetingsSection({ page, onPage }: SectionProps) {
  switch (page) {
    case "meetings.page.recording":
      return <MeetingsCardRedesign part="recording" />;
    case "meetings.page.alerts":
      return <MeetingsCardRedesign part="alerts" />;
    case "meetings.page.transcription":
      return <MeetingModelsCardRedesign />;
    default:
      return (
        <>
          <RecordingNoticeCard />
          <MeetingsPageList onPage={onPage} />
        </>
      );
  }
}

/** The page list, with the Transcription row saying so while the meeting models are missing or their download failed:
 *  recording meetings needs them, so that must not wait behind a click. Same store and words as the models card. */
function MeetingsPageList({ onPage }: { onPage: (id: string) => void }) {
  const { status, job } = meetingModelsDownload.use();
  useEffect(() => {
    void meetingModelsDownload.refresh();
  }, []);
  const state = status ? meetingModelsState(status, job) : null;
  const transcription =
    state === "missing" ? { text: t("Download needed"), tone: "warning" as const } : state === "failed" ? { text: t("Download failed"), tone: "problem" as const } : null;
  return <SectionPageList section="meetings" onPage={onPage} live={{ "meetings.page.transcription": transcription }} />;
}
