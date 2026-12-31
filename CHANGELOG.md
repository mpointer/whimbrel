# Changelog

Notable changes to Whimbrel. Releases ship to Mac and Windows at the same time.

## [Unreleased]

## [0.9.103] - 2026-12-30

### Mac and Windows
- Home has a new Clients tab. It shows each client or topic you named on a two-week line, with what you owe, what they owe you and what is overdue. Click a row to open it in place, or double-click for its page.
- Choose what you call the work you track, such as Clients, Customers or Projects, in Settings under Topics.
- Topic pages keep steps that need a second look under To review. A date read from your screen that you haven't confirmed says "Check date" instead of overdue.
- Sections of Home can be closed. Help is now in the sidebar, and the recording bar can show the in-meeting window.
- Ask finds the right notes, meetings and email more often, most of all for questions that need more than one source or ask about something that changed. It now sends more of your library with each question when the model has room for it.
- In Ask, an item added by a connected app no longer replaces what your own notes and meetings say just because it carries a later date. Ask gives both and says which came from the added item.
- Ask now skips menus, toolbars and other parts that repeat across an app's screens when it reads your screen captures to answer a question, so more of the answer comes from what you were looking at.
- In a very long Ask chat, a model that runs on your computer or your own server is now sent only the newest turns, about a quarter of what the model can read at once. Before, the whole chat was sent every time and could grow past what the model can read. Hosted models still get the whole chat.
- Ask searches email by meaning as well as by words.
- A question about a very busy day or week, asked of a model that runs on your computer or your own server, now lists the soonest events that fit what the model can read and says how many more there are. Before, a long list could be more than the model can read. Hosted models get the same list as before.
- A screen captured several times is sent to the model once.
- In Local-only mode, routines can now use Whimbrel's downloaded model.
- A model server on your own network or Tailscale now counts as local, so Local-only mode and excluded clients can use it. A switch under Custom server turns this off.
- Long recordings transcribed with Whisper no longer repeat one line over and over or skip stretches of speech.
- Routines no longer request a digest again every minute when a model's answer can't be read.
- Passwords and API keys that Whimbrel recognizes are now removed from the text of meeting slides, including slides already saved.
- Sync: meetings, transcript lines and captures that a computer missed after a failed upload now arrive.
- When backups are up to date, the Backups card now has a Replace key button, so you can make a new recovery key if someone else has seen your words.
- Replacing your recovery key no longer shows the section about this computer's library key.
- Going back to a backup no longer leads to recordings on that computer being deleted a week later.
- Whimbrel now leaves out most passwords you choose to show on screen, not only hidden ones.

### Mac
- You can now use your own model server, if it works like the OpenAI API: enter its address and model in Settings, AI, Providers, Custom server. The address, model and key stay on that Mac.
- A custom server on your Mac, your private network or Tailscale receives Gmail and Calendar text when a request needs it. A server at a public address receives it only if you allow it, and must use https.
- Whimbrel now warns you when the microphone fails to start.
- Messages about low disk space and stopped recordings now also show while Whimbrel is in front.
- Notes typed in Library during a recording are now saved as you type.
- Screen memory never reads text from common password managers.
- On Mac, you can now confirm or replace your recovery key from the Backups card, and restoring your library confirms the key you used.
- On Mac, the Save recovery key button now shows on the Backups card.
- Copy words, Print QR code and Save file now stay on screen while your new recovery words are shown.
- After Delete everything, what this Mac records next reaches your other computers and no longer replaces anything there.
- After you restore a backup, summaries you regenerate for meetings from before the restore now reach your other devices. Regenerate is no longer offered on a meeting recorded by another device, where the new summary would have stayed on this Mac.

### Windows
- Ask uses more context with your own model server when the server reports its context window. You can also set the window yourself in Settings.
- You can now use your own model server, if it works like the OpenAI API: enter its address and model in Settings, AI, Providers, Custom server. The address, model and key stay on that PC.
- A custom server on your PC, your private network or Tailscale receives Gmail and Calendar text when a request needs it. A server at a public address receives it only if you allow it, and must use https.
- Meeting links open in your browser instead of inside Whimbrel.
- Notes and summaries are saved while you type, even if you never pause.
- After Delete everything, what this PC records next reaches your other computers and no longer replaces anything there.
- If you delete your sync account and later make a new one, everything on this PC now syncs to it. Before, meetings that had already synced were left out.
- Whimbrel now tells you during a meeting if your disk is full and the recording is no longer being saved.
- If a recording doesn't stop cleanly, Whimbrel now repairs its audio file, and Compress all no longer risks deleting the audio.
- You can now move the in-meeting window by dragging it.
- While a meeting's calendar event is still on, its card on Home and its note now offer Resume recording. The new audio joins the same meeting, with one transcript and one summary. If you have edited the summary, Whimbrel asks whether to keep your edits.
- In Ask, the source numbers in an answer now stay inside the sentence instead of each going on its own line.

### Phones
- On Android, meeting reminders now always show the right number of minutes until the meeting.
- The Topics list now shows what you owe, what is owed to you and what is overdue for each client or topic.
- Sync: meetings, transcript lines and captures that your phone missed after a failed upload now arrive.

### Website
- The privacy page says what a custom server receives.
- Two new pages compare Whimbrel with ElevenAI and with Notion Notetaker, including where each is ahead today.

## [0.9.102] - 2026-12-25

### Mac and Windows
- Ask now knows when each thing it reads was saved. When something changed, it answers with the newest version and says what it was before.
- Fixed: after restoring a backup and choosing Keep this library, changes that were still waiting to sync when the backup was made could be missing on your other devices.
- Fixed: a screen capture or calendar event saved while a sync was running could be missing on your other devices.
- Fixed: the transcript of a meeting that ended during a sync could be missing on a device that runs an older version of Whimbrel.

### Mac
- Fixed: when you continue a meeting with a second recording, Ask during that recording now includes what is being said, not only the earlier recording.

### Windows
- If you join a calendar meeting late, its length now counts from when recording began, not from the scheduled start.

### Website
- The home page now links to the GitHub repository with a request for a star, next to the open source line under the download buttons.
- The page you see after downloading and the open-source page now ask for a star on GitHub, in all four languages.

## [0.9.101] - 2026-12-24

### Mac and Windows
- A meeting or transcript line whose first upload failed now reaches your other devices when it is retried.

### Windows
- You can confirm or replace your recovery key from the Backups card. Confirming also turns on backups on a computer that joined your account later.
- Restoring your library confirms the recovery key you used, so Whimbrel does not need to ask for it again.
- After you restore a backup onto a new computer, or start fresh, you can regenerate the summary of a meeting from the backup, and the new summary reaches your other computers. If two computers change the same meeting, the newest change wins on every device.
- The main button in confirmation cards and setup screens, such as **Forget it**, is readable again in light and dark.

## [0.9.100] - 2026-12-22

### Mac
- Away Mode can post its notice in Zoom 7's chat again. Before, it couldn't find the chat's message box, so it left the meeting and deleted the recording.
- You can install Whimbrel with Homebrew: `brew install --cask futuremeanswered/whimbrel/whimbrel`.
- If a recording ends while a calendar meeting is still going, you can now choose Resume recording on the meeting's card on Home or in its note. The new recording is added to the same meeting.

### Windows
- After you restore a backup and keep the restored library, meetings this computer recorded before the restore can be edited again, and their new titles and rewritten summaries reach your other computers.
- Add/Remove Programs lists Whimbrel's publisher as Future Me Answered, LLC.

### Website
- The footer links to Whimbrel on AlternativeTo, where you can leave a review.
- The comparison of local and open-source meeting note apps adds Yogurt and Note67.
- You can download Whimbrel for Mac and Windows without registering. The download page counts downloads by platform and version, with no name or email.
- Release news is now its own short form: just an email address, and nothing is sent until you confirm.
- A new early access form lets you ask for the phone app beta or tell us about your team for Whimbrel for teams, which isn't available yet.
- Comparison pages: rechecked every Granola and Littlebird claim against their sites on December 21, 2026. Littlebird's free plan now connects Gmail and Google Calendar only, with other apps on paid plans, and its paid plans can send a bot to a call you will not attend. Granola Enterprise is "from $35".
- A new page compares Whimbrel with Yogurt, including where Yogurt is ahead today (Linux, dictation, Windows 10). The local meeting note apps comparison now notes that Yogurt added hosted models on December 20.

## [0.9.99] - 2026-12-21

### Mac and Windows
- Ask about today or yesterday now reads the whole day: every meeting's summary, your activity through the day, and excerpts of what was said and on screen. Before, it read mostly the last few minutes.
- Ask now searches all of your activity, not only the latest, finds the matching part of a long page, and no longer passes over an older answer because it is old.
- Library search no longer ignores a word you typed because it is a common word in another language, such as "EIN".
- A trial or gifted plan now includes hosted backups until its end date.
- After a plan ends, Whimbrel says your backups were deleted only once they really have been.
- Renewing a lapsed plan just as the nightly cleanup runs no longer risks losing your hosted backups.

### Mac
- Ask no longer uses the summary of an episode you hid with "Hide episode". The screen text from that time can still be found. To remove it, use "Forget this activity range".
- Away Mode no longer leaves a meeting about 10 seconds after joining. Since 0.9.97 it wrongly decided that the meeting audio had not started.
- If Away Mode can't record the meeting audio before it has told the meeting that it is recording, it now deletes what it recorded and leaves, as it already does when it can't post that notice.

### Website
- Addresses without the trailing slash (like /pricing) now move permanently to the page, so search engines index the page instead of the redirect.

## [0.9.98] - 2026-12-17

### Mac and Windows
- Ask on a meeting now does what you ask of it, such as "Make me sound smart" or suggesting questions, instead of saying it could not find an answer, and it knows who was invited.
- New installs could not finish downloading their models ("Couldn't download models"), because one model file changed where Whimbrel downloads it from. Whimbrel now downloads that file from its own server.
- After you restored a backup and then went back to what you had, meetings and other items could appear twice. They no longer do. Second copies that are already there stay until you delete them.
- After going back, a change to an older meeting now updates it on your other computers instead of adding a second copy there. Deleting one now removes it everywhere.

### Mac
- Meetings: when Whimbrel has guessed speaker names (shown with ?), the meeting note says how many and offers "Confirm all names", so their voices are learned. Before, only the old meeting view had that button.
- A Mac that was removed from sync on another device can now ask to join again from Settings, Sync & Devices. One of your other devices then approves it, as with a new Mac. Before, it could never get back into sync.
- A Mac you removed from sync on another device no longer keeps joining meetings as the Away device. Away Mode pauses on that Mac, and Settings says why.
- After a restore, Settings, Backups no longer shows a "Confirm key" warning that had no button. It shows the normal backup status until confirming or replacing a key is built.
- Settings, Meetings: the help under "Detect meetings with no calendar entry" now says it also notices Google Meet, Teams and Zoom calls in Safari, Chrome, Edge, Arc or Brave. It used to say meetings in a browser tab were not covered.
- Manage on a connected Gmail, Google Calendar, Outlook or AI apps (MCP) integration opens that connector's own page in Settings, not the Connectors list.
- In Settings, Sync & Devices, a Backups problem now shows in red in the list of pages, so it no longer looks like a healthy state.
- Settings: Sync & Devices and Connectors now open on a short first page with a list of pages, like Meetings, AI and Memory & Privacy. Your devices, approvals and Sync now stay on the Sync & Devices first page. The Backups row shows the backup status. Each connector has its own page, and your own Google Cloud project is on the Gmail page.
- Settings: Meetings, AI and Memory & Privacy now open on a short first page with a list of pages, as in System Settings. The recording notice, Local-only mode, Memory, Never captured and What leaves this Mac stay on the first page. Search still lands on the right row, and buttons that send you to AI settings open its Providers page.
- Settings, Memory & Privacy: Keeping data and Recordings and slide images are back on the first page, so how long data is kept is never behind a click. The page that was Keeping and cleanup is now Clean up.
- Settings search finds more rows: the retention periods for screen text, meetings and conversations, the audio and image shrinking periods, each provider's monthly budget and Sync to devices, the OpenRouter model, and the image search key. Searches of one or two letters match only the start of a word, and results that match at the start of a word come first.
- Settings search finds settings by their name and keywords in the app's language (German, Spanish, French, Portuguese), and shows results in that language. English words keep working.

### Windows
- Meetings: when Whimbrel has guessed speaker names (shown with ?), the transcript says how many and offers "Confirm all names", so their voices are learned.
- Settings search finds more rows: the retention periods for screen text, meetings and conversations, each provider's monthly budget, the image search key, and the OpenRouter model. Searches of one or two letters match only the start of a word, and results that match at the start of a word come first.
- Settings search finds settings by their name and keywords in the app's language (German, Spanish, French, Portuguese), and shows results in that language. English words keep working.
- A PC that was removed from sync can ask to join again from Settings, then be approved on another of your devices.
- Meetings, Import, Recordings brings in an audio file from your phone or another recorder (.m4a, .mp3 or .wav) and transcribes it on this PC like a meeting you recorded. The audio stays on this PC.
- In Settings, What leaves this PC lists your Google addresses one per line. An address no longer breaks at a hyphen unless it is wider than the whole row.
- Meetings: "Sign in to Whimbrel" opens the AI Providers page, where you sign in, and "Choose a model" opens the AI Tasks page, where the preferred provider is chosen. Both used to stop on the first AI page.
- Settings: a status chip on a page row that wraps to several lines, at large text in a narrow window, now has room above and below its words and less rounded corners.
- The notes above Record now have more room between lines.
- Restore your library from a backup with your recovery key, on a new computer or over the library this one has. You can go back to what you had for 30 days.
- Settings: a page row that needs attention now shows its state as a status chip with a warning or error sign, as Settings cards do. That covers a transcription download that is needed or failed, an Ollama or model warning, a Google account that needs reconnecting, the assistant server not running after a failure, and backups in trouble. Normal states stay plain text.
- Settings, Sync & Devices and Connectors are shorter. Sync & Devices keeps sync and your devices on its first page, with pages for the phone beta, Backups and Tell a friend; the Backups row shows its status. Connectors lists Google Calendar, Gmail and AI assistants, each with its state, such as who needs reconnecting.
- The Google AI Studio billing switch is now with the Google key in Settings, AI, Providers.
- Settings, Sync & Devices: going back from Backups puts focus on the Backups row again, and the Backups page opens at its top at large text sizes. Settings search finds Backups.
- Settings, Memory & Privacy, Meetings and AI are shorter: each opens on a first page with its privacy settings and lists its other pages below. Memory, Never captured, Keeping data, the recording notice and consent reminder, and Local-only mode stay on the first pages. A search result opens the page that holds the setting, and Alt+Left goes back.
- Settings: budget bars have an outlined track, so an empty one no longer looks full in high-contrast themes.
- Settings search no longer leaves "That setting isn't shown right now." over a card that was slow to load.
- Settings, Sync & Devices: the button under the Backups card is inset like the rest of the card.
- After restoring a library, you can choose "Start fresh with this library": your sync copy is replaced by this library, and your other computers are signed out and keep their own libraries.
- When another computer has started fresh, signing in here keeps this library and sends up anything the new sync copy is missing.
- With no calendar connected, Home now offers Start recording beside Connect a calendar, and the tray menu has Start recording when nothing is recording.
- Settings, Memory & Privacy: a new "What leaves this PC" card on the first page, as on the Mac. It lists AI providers, the sync relay, the update check, Google and TypeSafe: when each sends, what the other side can see, and this PC's state today, with a link to the full list on the privacy page.

## [0.9.97] - 2026-12-12

### Mac and Windows
- Local-only mode's description now says what still uses the network: sync, updates, model lists and downloads, and connected accounts.

### Mac
- If Away Mode is on for more than one of your Macs, only one of them joins for you. Turning it on asks before moving it from another Mac, and Settings shows which Mac it runs on.
- Away Mode stays out of a meeting you're in on another Mac or Windows PC. If you join after it has, it leaves, and keeps what it recorded when that is 2 minutes or more.
- Right-click an upcoming meeting and choose "Don't join this one for me" to have Away Mode skip it, from any of your Macs.
- Away Mode records the meeting's audio only. It no longer turns on this Mac's microphone, so it doesn't record the room around an unattended Mac.
- Away Mode keeps recording past the hourly "Still recording?" check and through quiet stretches; it ends when the Zoom meeting does. If the recording stops early anyway, Whimbrel leaves the meeting and marks it "Left early: the recording stopped before the meeting ended".
- Away Mode posts its chat notice only after the meeting audio is recording. If the audio can't be recorded, Away Mode leaves the meeting and marks it "Left early: Whimbrel couldn't record the meeting audio". Any audio recorded before that is kept.
- If Away Mode can't post its recording notice in the meeting chat (for example, the host turned chat off), it stops recording, leaves the meeting and deletes what it recorded, before any transcript or summary is made. The meeting is marked "Left: couldn't post the recording notice in the chat" and you get the usual missed-meeting follow-up.
- Away Mode checks the Accessibility permission before it joins. When the permission is off it does not open Zoom, and the meeting says "Couldn't get in: Away Mode needs the Accessibility permission", with a button that opens the setting. Settings shows the same note under the Away Mode switch while it is on and the permission is off. Before, the meeting said Zoom didn't open.
- Away Mode now recognises Zoom 7's mic, camera and Leave controls. It no longer leaves a meeting it joined muted with the camera off as "couldn't confirm your mic was muted".
- If you join a meeting on another device soon after Away Mode joined it for you, Away Mode no longer deletes an earlier recording of that meeting along with its own short one.
- Away Mode: a short recording it deletes after you join on another device now waits for its summary to finish first, and leaves no "summary failed" note behind.
- Away Mode: if you quit while it is deleting a short recording, the recording is kept with the label "left for another device".
- Away Mode: turning it on in Settings while another Mac runs it still asks "Move it to this Mac?" if you close Settings during the check. The question shows the next time Settings opens.
- Away Mode's settings checks no longer run alongside the regular settings sync, and none run when the app opens without its library.
- Local-only mode now turns off question alert emails, which would send meeting text through Gmail. The alert still shows on the Mac, and your email choice comes back when Local-only mode is off.
- Delete this client can also remove your backups. With hosted backups on, tick "Remove from backups too": Whimbrel asks once more, deletes every current backup (not only this client's) and starts a new one. Without it, the delete says older backups may still hold the client until they expire, up to a year.
- Automations says why a scheduled routine didn't run: the spending limit (and when it resets), a provider's monthly budget, the model that didn't answer, or the database's error. The line clears once the routine runs. Run now gives the same reason, and when the routine check fails, the note adds what the database said.
- Question alerts can get through a Focus or Do Not Disturb. Allow Time Sensitive Notifications for Whimbrel in System Settings, Notifications. Settings, Meetings says how.
- Settings → Sync & Devices lists this Mac first, marked "This Mac", then your other devices by when they last synced. Removed devices no longer show.
- When you approve a Mac, Windows PC or Android phone that you reinstalled or signed in to again, its old entry is removed. Old iPhone entries still need removing by hand.

### Windows
- When you approve a PC, Mac or Android phone that you reinstalled or signed in to again, its old entry is removed. Old iPhone entries still need removing by hand.
- When you're on a Zoom call for a meeting on your calendar, or record that meeting, this PC tells your Away Mode Mac, so it doesn't join for you. Settings → Sync & Devices shows which Mac runs Away Mode.
- Automations says why a scheduled routine didn't run: the spending limit (and when it resets), a provider's monthly budget, the model that didn't answer, or the database's error. The line clears once the routine runs. Run now gives the same reason, and when the routine check fails, the note adds what the database said.

## [0.9.96] - 2026-12-10

### Mac and Windows
- If you delete your sync account on one device, your other computers now sign out of sync instead of starting a new account. Your meetings and notes stay on them.
- Settings → Sync & Devices shows when each device last synced, so old entries are easy to spot and remove.
- Settings and meeting transcripts explain how to teach Whimbrel voices and how to enter several names.
- New installs now tell us, on the daily update check, which week Whimbrel was installed, roughly how long ago, and whether a meeting has been recorded. It sends nothing about the meeting. The first run says so, and "Send anonymous install counts" in Settings turns it off. Computers that already had Whimbrel send none of this.
- Windows now sends the same random identifier on its update check as the Mac, which changes every week, so installs can be counted.

### Mac
- Away Mode: when it joins a Zoom meeting, the app now logs what Zoom's mic, camera, audio and leave controls show, and whether leaving worked, so a failed join can be explained. The log holds those control labels only, never meeting titles, names or chat.
- Away Mode: when it leaves a Zoom meeting because it couldn't confirm you were muted with the camera off, the meeting now says which: "Left: your camera was on" or "Left: couldn't confirm your mic was muted".
- Settings, AI: each provider with a saved key now has a Model menu that lists its models, so you can choose the model it uses. Before, only the default provider's model could be chosen.
- Settings, AI: a provider with no monthly budget shows this month's spending as a figure. It no longer shows a moving bar that looked like something was still loading.
- Settings, AI: a provider's spending this month now names the day it counts from ("Since December 1"), so it is not mistaken for the last 30 days shown above it.
- Clicking a speaker's name in a meeting transcript opens the naming menu again, so you can confirm or fix names and Whimbrel can learn voices.
- When scheduled routines can't run, Automations and the Routines inbox now say why and since when, instead of skipping without a word. The note goes away once routines run again.

### Windows
- The installer now shows the Whimbrel icon and artwork.
- Updating no longer stops near the end with "Error opening file for writing" for node.exe.
- In Automations, opening a routine's result in History now shows all of it: the whole text, its open loops and, for the Daily Brief, today's events. You can select and copy any of it.
- When scheduled routines can't run, Automations now says why and since when, instead of skipping without a word. The note goes away once routines run again.
- One-to-one meetings from your Mac's calendar now show on Today and Upcoming.

### Phones
- A phone says when your sync account was deleted from another device.
- The Android app is now in Spanish and French, including Canadian French. Ask answers and reads aloud in the same language.
- You can delete your sync account from Settings on iPhone and Android.
- Settings → Devices shows when each device last synced, so old entries are easy to spot and remove.
- Android now targets Android 16, which Google Play requires.

## [0.9.95] - 2026-12-08

### Mac and Windows
- There is now one place to ask: a bar at the foot of every main screen except Settings. Cmd-K (Ctrl+K on Windows) goes to it. The Ask button in the header, its Cmd-Return shortcut and the separate field on Conversations are gone.
- Conversations no longer get titles or previews like "Context missing…". The question is shown instead, and existing bad titles are repaired.
- Today's time line now shows your two most recent earlier meetings, with Show earlier for the rest, so Coming up is in view sooner.
- Meeting summaries are now written as short headed sections with bullets that are quick to scan. Summaries you already have are not changed.
- Under a finished summary, "How is this summary?" now offers Regenerate after Not good, suggests a stronger model when the small built-in model wrote the summary, and can open an email to us with the rating and the model used. The email holds no summary or transcript, and nothing is sent unless you send it.
- Today now says why it is empty (no calendar, nothing recorded, no meetings today, or a quiet rest of the day) and offers Connect a calendar or Start recording.

### Mac
- If Whimbrel crashes, it now offers a short report you can email us. It leaves out email addresses, meeting titles and your user name, and nothing is sent unless you send the email yourself. You can turn the offer off.

### Windows
- A meeting's page shows who was there on one line under the summary, with "+N more" for the rest. The meeting title uses the app's usual font. A failed summary now says why in plain words.
- "See Plus" on the Backups card now opens the plans page. It showed "That page is not one Whimbrel opens."

### Phones
- On Android, Ask can take your question by voice, recognized on your phone only, and read an answer aloud. Voice input needs Android 12 or later.

## [0.9.94] - 2026-12-07

### Mac and Windows
- Calendar sync saves each update in one step, so a failed sync can no longer leave a calendar half updated. A calendar check that finds no changes no longer restarts search indexing.

### Mac
- You can restore your library from a backup: on a new computer while it waits for approval, or over the library you have now. Whimbrel keeps what you had, so you can go back.
- After a restore, the topic vectors are rebuilt along with the search index, so topics group by meaning again.

### Windows
- After a restore, the topic vectors are rebuilt along with the search index, so topics group by meaning again. The "Search by meaning is still being built" line counts them too.
- Settings > Sync & Devices shows a Backups card when sync is on. It says whether hosted backups are available to your account and what state they are in.
- In Settings > Sync & Devices, the Backups card has Save recovery key. It makes your account recovery key (24 words), lets you copy the words, print them as a QR code or save them in a password-protected file, and asks for three of the words back before it stores the key and turns backups on. Copied words leave the clipboard history and are cleared after 60 seconds.
- "Remove from backups too" is now a choice when you delete a client and your backups are on. Ticked and confirmed, it deletes every backup you have and makes a new one tonight. If this computer cannot reach the server, or a backup is running, the removal waits and runs when it can. Left unticked, nothing changes.
- Backups can now test themselves. "Test restore now" on the Backups card downloads your newest backup, opens every piece and builds a temporary library from it, then deletes it, and says whether it passed. Once a month, on power and not on a metered connection, Whimbrel runs the same test by itself.
- The installer and the app are now signed. Windows shows Future Me Answered, LLC as the publisher, not "Unknown publisher".

## [0.9.93] - 2026-12-05

### Mac and Windows
- Meeting prep no longer fails when the model's answer is cut short, and no longer shows a technical error in Automations.
- Older meeting notes no longer show "Regenerate the summary to add sources." in an otherwise empty margin.
- Ask now searches your meeting summaries, so it finds what a meeting covered even weeks later.
- Newsletters, alerts and other automated mail no longer become next steps in Topics.
- Your computers now send your phone two weeks of calendar. Meetings known days ahead are also now filed under their topics.

### Mac
- A meeting with many invitees now shows one line of names, then "+N more" to see everyone. On Today this keeps long invite lists from filling the screen. On a meeting note, the attendees now sit below the summary.
- In Sync & Devices, the Backups card can save your account recovery key as words, a QR code or a file. Whimbrel then asks you to type three of the words to confirm you saved it.
- Large meetings no longer split a few voices into dozens of speakers. Whimbrel names speakers from the whole conversation, including meetings recorded in parts, and "Confirm all names" confirms every suggested name at once so Whimbrel learns those voices.

### Phones
- "Prep ready" on your phone now opens the brief your computer wrote for that meeting.
- Today can now show tomorrow, this week and next week, so you can prepare ahead. A meeting you've recorded before links to the last one.

## [0.9.92] - 2026-12-03

### Windows
- When a summary can't go to a hosted model because the meeting may hold Google Calendar text, Whimbrel now says so instead of saying no model could answer.

## [0.9.91] - 2026-12-03

### Mac and Windows
- Whimbrel no longer stops picking up Google Calendar changes after a lot of events change at once, such as a long recurring series being moved.
- Groundwork for freeing about 475 MB of disk on large libraries that hold an old duplicate copy of captured screen text. Nothing is removed by this release: the cleanup only runs when it is started on purpose, and only after a backup.
- A meeting synced from your other computer now keeps which calendar it came from, so hosted models such as Gemini can summarize meetings from your Mac's Calendar app.

### Mac
- Sync & Devices has a Backups card showing when your library was last backed up, with Back up now.

## [0.9.90] - 2026-12-02

### Mac and Windows
- A long meeting with a percent sign or an ampersand is no longer mistaken for an excluded client's meeting, so hosted models can summarize it again.
- A local summary that runs out of room is no longer treated as finished, and long meetings are split smaller for Ollama.

### Mac
- You can select and copy transcript text again, across several lines, and Copy transcript now shows "Copied" when you click it.
- When a summary fails, Whimbrel says if a model was skipped or ran out of room.

### Windows
- Calendar and Gmail syncing now uses one background process for Calendar and one for Gmail, shared by all your Google accounts. Before, there was one per account and service (not one in total, as the 0.9.87 notes said), so three accounts ran five, and each hourly sign-in renewal started more for a few minutes. That is about 200 MB less memory with three accounts.

### Phones
- Android: Download in the update banner opens the new version in your browser, and Android's installer takes it from there. Whimbrel no longer installs updates itself, which Google Play Protect had flagged as harmful.

## [0.9.89] - 2026-12-01

### Mac and Windows
- Whimbrel stores each new screen capture once instead of twice, once all your devices run this version or later. Captures you already have are unchanged.
- Whimbrel now keeps track of captured screen text in one place, a first step toward using less disk space. Nothing changes in the app yet.
- When Google turns down an email or calendar event that Whimbrel was asked to send or add, the failure now says why in Google's own terms, for example "Google rejected the email send request. (Gmail API returned 403 (insufficientPermissions))". This covers routine results, approved actions and Send recap.
- Syncing uploads each meeting and its transcript once instead of twice, once every device you sync with is up to date. While a device still runs an older version, syncing works as before.
- Whimbrel uses less CPU in the background keeping your phone's topic pages up to date.

### Mac
- On Automations, click anywhere on a routine's result to open it. An open result shows all of it: the whole summary, the open loops, the day's events for the Daily Brief, and a custom routine's full text, which you can select and copy. Each result also names its routine.
- Fixed a crash right after Run now finished a routine. Whimbrel read the routine list on the wrong connection while a background job (reply priorities) was using it, and the app quit.
- When Run now cannot start a routine, it now says why instead of "Couldn't run it. Try again.": routines are paused while a client's items are deleted, routines have not started yet, or the database's own error, for example "Couldn't run EOD Recap. The database said: database is locked".
- Fixed a rare crash when you opened Settings, Meetings, Voices or pressed Forget there.

### Windows
- While your excluded-sites list has sites, a browser that is slow to give its page address, as Firefox can be while it starts, no longer holds up Memory. After 2 seconds that window is skipped and nothing from it is saved, the same as a window whose address can't be read.

## [0.9.88] - 2026-11-30

### Mac and Windows
- You can write your own routines. On Automations, New routine asks for a name, what it should do in your words, when it runs (every day, on chosen days, once a week, or after each meeting), and what it reads: meetings and their summaries, transcripts, calendar events, past routine results, and, only if you choose them, captured notes and Gmail threads. The dialog says exactly what each run reads, and names the AI provider it goes to when the model is hosted. Custom routines run on your main device, sync to your other devices, and you can have up to 10.
- Every routine except Meeting Prep has Run now, which runs it once on this device. The spend cap, budgets and client exclusions still apply.
- A custom routine can propose an email draft. It waits for your approval with the recipient, subject and whole message. Open in Gmail fills in a new email in your browser, and you send it yourself. Whimbrel never sends it.
- Whimbrel uses much less CPU in the background when you keep a notes vault. Updating your topic notes takes about a second instead of over a minute.
- Whimbrel uses about half as much CPU when it prepares new screen text and email for search.

### Mac
- Fixed a crash when a recording started, or when Whimbrel asked whether you were still recording. The in-meeting window and Whimbrel's other small windows could get stuck resizing themselves until the app quit, on some display setups. They now size themselves in one step.
- The small meeting window offers Stop while a detected or calendar meeting is starting, as the menu bar and the main window already do. After you press it, the button says Saving until the meeting is saved.

### Windows
- Stop no longer waits for a Pause or Resume to finish. The meeting window, the bar at the top and the live meeting screen offer it at any time, as the tray menu already did.
- You can now list sites that Memory never captures, in Settings, Memory & Privacy, Never captured. The list syncs with your Mac's. In Edge, Chrome, Brave, Vivaldi, Opera, Arc and Firefox, nothing from a page on one of those sites, or a subdomain, is saved, and the hotkey panel says the site is excluded instead of reading it. While the list has any sites in it, a window from those browsers whose page address Whimbrel can't read is not saved either. Other browsers are not checked yet.

## [0.9.87] - 2026-11-30

### Mac and Windows
- The Daily Brief and the Today digest now read the whole day too, not just the last hour or two. Like the End-of-day recap, they start with your meetings and what was decided, sample your screen across every hour, skip permission prompts and system screens, and are written to you ("You shipped..."), leading with the main outcomes and kept short.
- Syncing a large backlog from your other devices is faster. Whimbrel now saves many incoming items in one step instead of two disk writes per item, so a first sync on a new device finishes sooner and uses less disk activity. If one item cannot be saved, the items before it are kept and the sync tries it again next time.
- Whimbrel stores fewer repeat screen captures. A capture is skipped when the only change since the last one is a ticking clock, a blinking cursor, a spinner, or a relative time such as "5 min ago". Any change to a real value, such as a number, a name, or a status, is still saved.
- Whimbrel's database takes up less space. It no longer keeps a second, unused copy of the search data for screen text and meeting transcripts. The space comes back the next time Whimbrel tidies the database.
- Whimbrel now clears routine run history, AI usage records and finished background tasks after 90 days. It also clears activity summaries once the screen text they came from has been deleted under your retention setting.
- Whimbrel does less background work while you're away: topic pages for your phone are checked faster, and email thread summaries that were interrupted when Whimbrel quit now finish instead of waiting for the next email in that thread.
- Whimbrel uses less CPU in the background when you've excluded a client from hosted AI models. It now checks what to keep out once for the whole app instead of once for each of its background tasks.
- Forgetting an episode now also removes the older stored copy of the screen text it was built from. Before, that copy stayed in the database. A few screen captures that were saved without their searchable copy (a failed save used to be ignored) are now saved in full the next time Whimbrel starts, but only when it is certain the save failed. Captures from an episode you forgot in an earlier version are never brought back, and any such leftover that cannot be told apart from a failed save is now hidden from export, sync to older devices and the topic review screens (it is still removed by your retention period, by forgetting and by the secrets cleanup, and a cleanup in Settings is planned). From now on a capture is saved together with its searchable copy or not at all.
- Whimbrel uses much less memory. The search model used to take about 740 MB and stay loaded the whole time the app ran, because every screen capture and background check woke it. Now it takes about 110 MB while loaded (Whimbrel reads its big word table straight from its file, only for the words in your text, and its tokenizer uses a much smaller table), and it is dropped two minutes after you stop searching, so an idle Whimbrel drops from about 790 MB to under 100 MB. New screen text is prepared for search by meaning in one batch every ten minutes, and is still found by word search straight away. Preparing 300 notes for search now peaks under 200 MB instead of about 830 MB. Search results are exactly the same, so nothing is re-indexed, and the model loads again after a quiet spell in about a tenth of a second.
- Syncing between your devices uses less data. Whimbrel now squeezes each meeting, transcript and capture before it encrypts and sends it, so what goes over the network and sits on the sync service takes about a third less space. It only does this once every device you have paired has updated to this version, so a device that has not updated yet keeps working and nothing is lost. Until then syncing behaves exactly as before.

### Mac
- Making a transcript after a meeting uses much less memory. Whimbrel reads the recording directly, once, instead of writing a temporary copy and decoding it twice. Transcripts and speaker labels come out the same.

### Windows
- Whimbrel windows open lighter and faster on Windows. Each window now loads only the language you use (plus English as the fallback) instead of every language at once. Switching language in Settings still works right away.
- Calendar and Gmail syncing on Windows no longer starts a new background process every 5 minutes. It keeps one running between checks, so the brief spike in CPU and memory is gone. If that process crashes or stops responding, Whimbrel restarts it, waiting a little longer after each repeated failure, and it stops it when you quit, when it has sat unused, or before an update installs. Syncing still pauses while the PC is locked or asleep.
- Whimbrel on Windows now decides whether a screen is a repeat the same careful way the Mac does. It used to skip a capture when the text was merely close to the last one, which could drop a screen where only a number, a name or a status changed. Now a capture is skipped only when the text is identical apart from a ticking clock, a blinking cursor, a spinner or a relative time such as "5 min ago".

## [0.9.86] - 2026-11-29

### Mac and Windows
- The End-of-day recap now covers your whole day, not just the last hour or two. It starts with your meetings and what was decided in them, then samples your screen across every hour, and it reads far more than before. Activity Monitor, permission and approval prompts, and terminal agent prompts no longer count as work or show up as open loops. The weekly digest reads the same way across the whole week.
- The End-of-day recap and weekly digest are written to you ("You shipped...") instead of switching between "the user" and your name, lead with the most important outcomes, and are shorter.
- If your Mac or PC was asleep, or Whimbrel was closed, at your End-of-day recap time, it now makes that day's recap the next morning (from 6:00), once. It never makes up an older day, and never repeats a day that already has a recap, including one from another device. The email names the day.
- Changes from your other devices now show up sooner. Whimbrel syncs as soon as you come back to it, and a few seconds after you make a change here, instead of waiting for the next minute. The one-minute check now varies a little in timing, and on Windows a sync that keeps failing now waits longer between tries (up to 15 minutes), as it already did on the Mac.
- When your Mac or PC is on battery, or you haven't used it for 5 minutes, Whimbrel checks for changes from your other devices every 5 minutes instead of every minute, which saves battery. It still syncs as soon as you come back to it, a few seconds after you make a change, and every minute while it records a meeting.
- The Obsidian vault no longer does any work every 5 minutes when nothing in Whimbrel changed, and it no longer re-reads notes you haven't touched. If you save a note in Obsidian just as Whimbrel is about to update it, Whimbrel leaves your note alone and updates it on the next round, so your edit isn't lost.
- Ask now answers "what meetings do I have tomorrow?" (and today, this week, "when is my next meeting") from your calendar, with a short list of time, title and who is in it, or "Nothing on your calendar tomorrow." Before, it searched only what Whimbrel had saved and could answer with a long "no". With no calendar connected, it says so in a sentence and tells you how to connect one. Google Calendar events are sent only to models that may receive them, as before.
- Ask now reads every event on your Google Calendar on the Mac and on Windows, not only the meetings, so an appointment with nobody else on it, or an all-day event, shows up and an empty day gets "Nothing on your calendar tomorrow." instead of "No meetings". Google Calendar events are still sent only to models that may receive them.
- Whimbrel starts and opens its background connections faster and with less waiting on the database. Searching and saving use less processor time, and the search model leaves memory after 10 minutes unused and loads again when needed. The database refreshes its search statistics once a day.
- Ask on your iPhone and Android phone now answers "what meetings do I have today / tomorrow?" and "when is my next meeting?" from the meetings your computers sync to the phone, with a short list of time, title and who is in it, or "No meetings on your calendar tomorrow." The phone only holds today and tomorrow, so a longer stretch says so. With no computer calendar synced yet, it says no calendar is connected and how to connect one.
- Once a meeting or transcript has reached your other devices, Whimbrel no longer keeps a second copy of it waiting to send, so the database takes less space. Whimbrel tidies up the database only while you are away, and only when at least a tenth of it is free space.

### Mac
- Whimbrel now does much less in the background while your Mac is asleep, locked or showing the screen saver: it stops reading your calendar, watching for meetings and capturing screen text, and picks them up again when you are back. Background jobs such as meeting summaries pause only while the Mac sleeps. A meeting you are recording is never paused.
- The calendar is read when it changes instead of every minute, and Whimbrel's timers now let the Mac group their wake-ups, which saves battery.
- Transcribing a meeting loads the speech model once instead of two or three times, so it finishes sooner.
- Whimbrel keeps less memory for slide thumbnails and skin images, and cleans up leftover temporary audio files when it starts.
- On a new install, meeting audio is compressed after 7 days instead of 30 (about 29 MB an hour instead of 230). If you already use Whimbrel, your setting stays as it is.

### Phones
- Android: Install on the "Whimbrel is available" banner now downloads the update in the app and opens Android's installer, which asks you to confirm. The first time, Android asks you to allow Whimbrel to install apps. Before, the banner only opened the download in the browser.
- Android: Settings has a Check now button for updates. Before, the phone checked at most every 6 hours, so a new version could take that long to show.
- iPhone and Android: The phone no longer redraws its screens and resets all your meeting reminders every minute when a sync finds nothing new. Reminders are now only reset when a meeting is added, moved or removed, or when you change the reminder settings. This saves battery.
- Android: Meeting reminders are refreshed once an hour instead of more often, and not at all while the battery is low.

### Windows
- Whimbrel's background work (reading the screen, syncing, checking your calendar and Gmail, the job loops) now runs on the PC's efficiency cores at a lower priority, so a laptop stays cooler and lasts longer. Recording and live transcription are not slowed down.
- When the PC goes to sleep, the screen is locked or the screen saver runs, Whimbrel stops checking for meetings, your calendar and Gmail, then does one round as soon as you are back. A recording in progress is never paused, and summaries and other background jobs still run while the PC is locked on AC power.
- During a meeting the live transcript sends only the new lines every few seconds instead of the whole transcript each time.
- A hidden or minimized Whimbrel window no longer refreshes its pages in the background; it refreshes once when you open it again. A few small background checks now wait for a change instead of looking every few seconds.

## [0.9.85] - 2026-11-28

### Mac and Windows
- When the drafted answer starts with a heading such as "Answer", the live question alert now shows the first line of the answer itself. The heading shows only when the answer has no other text.
- When you continue a meeting on the Mac, transcript lines of its earlier part that finish transcribing while you record the next part now reach your other devices, including ones that were already up to date. Before, those lines could stay missing there.
- Sync with your other devices now uses a current, patched version of the encryption library for its secure connection. If the Mac's or PC's certificate store can't be read, sync uses a built-in set of trusted certificates instead of stopping.
- Signed out, Plan & billing now lists the Plus and Cloud plans with their prices. Sync & devices no longer flashes the phone beta card before your device list loads.

### Mac
- When Whisper transcribes (multilingual meetings, a custom model or large-v3-turbo), it now runs on the Mac's GPU. Telling speakers apart now uses all the performance cores: a 3-minute recording went from about 100 seconds to under 35. Transcripts are unchanged.
- Reading on-screen text and writing system audio no longer happen on the main thread, so a slow app or a large window no longer makes Whimbrel stall. An unchanged window is not read again.
- The meeting brief opens at a fixed size and scrolls inside, and the meetings list builds only the rows on screen. This removes the likely cause of a crash seen after closing the brief with a long meetings list.
- A meeting with no topic no longer logs an error each time the meetings list loads.

### Windows
- After you choose "Keep recording" on "Still recording?", the recording no longer stops at 4 hours. It goes on until the next check, as on the Mac, and always stops at 6 hours.
- While screen capture is paused, idle or locked, Whimbrel no longer wakes 100 times a second. It checks once a second, which saves CPU and battery.

### Website
- New Littlebird vs Granola comparison page, a clearer title on the comparison page, and French search results now find the French pages outside Canada too.

## [0.9.84] - 2026-11-27

### Mac and Windows
- The live question alert now shows the drafted answer as plain text: no more `**`, `#`, `-` bullets, backticks or link addresses. Link text stays, and a lone `*` like "2 * 3" is left alone.
- A skin's texture (paper, grain or grid) now draws on the page background, faintly: it moves the page color by at most 4 percent in luminance, and it is off in High Contrast, Windows forced colors and Mac Increase Contrast. Cards and inputs stay flat, and Thread looks as it did.
- A skin with a double border (Almanac) now draws two lines with a gap, inside the edge, so cards keep their size. The whole border is at most 6 points thick. A line under one point still draws as one. On Windows, a skin's surface corners are now one and a half times its radius, as on the Mac. Thread looks as it did.
- A skin's motion now works. With motion set to subtle, Home sections fade in and rise a little, buttons and links ease between states, the "now" marker settles into place and cards and panels fade open. With none, or when Reduce Motion (Mac) or Show animations (Windows) asks for less, nothing animates. The recording indicator and consent banner never animate from a skin. Thread looks as it did.
- A skin's header image now shows at the top of Home, under a scrim so text beside it stays readable (unless the skin marks it text-free), and its badge image sits above Home's content. The skin maker no longer offers a background image, and a skin that has one shows nothing there.
- A skin's dividers now show on Home: a rule above each section after the first, rules between the rows of the ruled time line (none beside the next meeting), and the line time line's spine in the same style (hairline, chalk, double or dotted). They are decoration and are not read aloud. Thread has none and looks as it did.
- Each skin card in Settings now shows the real Home drawn from sample text in that skin (type, shape, dividers, header band, images and texture), instead of the old preview. It is a still picture: it does not move, uses none of your data, and is hidden from VoiceOver and Narrator, which read only the skin's name and tagline.
- Classic, High Contrast and Hypermodern now choose their own Home parts. Classic shows up next in a framed box with small-caps section labels. High Contrast shows it in a box too, with ruled rows between meetings. Hypermodern shows it as large numerals, with a prompt-style ask bar. Thread looks as it did, and your own skins are unchanged.

### Mac
- A meeting row whose attendee chips filled the row to the point (Retro Terminal's monospaced type) no longer wraps its last chip onto a second line that the next row drew over, so every attendee shows.
- A skin's type now reaches more of the Mac. Titles use the skin's display face, weight and italic, times use its numerals face, and captions and section labels use its label face, weight, italic and caps, including small caps. Body text uses the skin's weight, with emphasis two steps heavier. Notes and note titles keep their reading face, and Thread looks as it did.
- Home now draws the skin's header band above the greeting, as the other tabs do. A skin with no band, including Thread, looks as it did.
- Return in the Settings search field now opens the first result.
- A Settings search hit on a setting that isn't shown right now (Manage subscription on a free plan, a device name when signed out) now says "That setting isn't shown right now." under the search field, and to VoiceOver. A hit that is found is announced as "Showing" and the setting's name.
- Plan & billing no longer stays on "Checking your plan…" when it can't reach billing: it offers Try again.

### Windows
- "Still recording?" now comes to Windows. After 1 hour of recording, then every hour after "Keep recording", it asks; "Stop now" stops the recording, and with no answer in 5 minutes it stops and is trimmed to the last words plus 30 seconds, as "Still in a meeting?" does. Settings → Meetings → "Ask if I'm still recording after" sets the hours (Off, 1 to 4) on this PC. While "Still in a meeting?" is asking, it waits, and a paused recording is not asked until an hour after it resumes.

### Website
- A German site at /de/, in formal Sie, like the Spanish and French ones. Privacy, terms, compare and the changelog stay in English.
- A blog at /blog/, linked from the footer. It loads from Soro, and the privacy policy says so.

## [0.9.83] - 2026-11-25

### Mac and Windows
- Tell a friend: the menu bar or tray, the popup and Settings → Sync & Devices can copy a short message with a link to Whimbrel to paste wherever you like. Nothing is sent from Whimbrel, and no code or reward is involved yet.
- The skin maker no longer offers whole-page layouts. It offers the five Home element choices. Skins you already have load as before.

### Mac
- The live transcript no longer repeats one line's text in every row said by the same person within a minute.
- On the live meeting screen the transcript column grows with the window, slides appear under the notes as they are captured, and an alert's jump or a cited line in Ask highlights and scrolls to that line again.
- The live transcript follows the newest line, and stops following while you scroll up.
- "Still recording?" now asks after 1 hour instead of 2, for anyone who never changed it (a choice you made stays). If it gets no answer, the recording stops and is trimmed to the last words plus 30 seconds, the same trim "Still in a meeting?" uses. A short filler line like "Thank you." from near-silent audio no longer delays "Still in a meeting?" or cancels its prompt.

### Windows
- The "Next, in N min" label in the next-meeting infobox is now in the main text color, so it reads at 4.5:1 on every built-in palette. It was in the accent color, which fell short on Default, Slate and four others.
- Narrator now reads a corner alert (for example "Meeting detected" or "Question for you") when it appears, and Tab reaches its buttons. With no screen reader running, alerts still open without taking focus. This was a known issue in 0.9.82.
- Skins can now set font weights, italic, and separate fonts for numbers and labels. Thread looks the same as before.
- When a skin's colors are hard to read against Home's parts, Windows adjusts them, as the Mac does, and says which colors it changed.
- Short filler lines such as "Thank you." no longer delay "Still in a meeting?"

### Website
- The home and download pages have a Tell a friend block that copies the same message as the apps, in English, Spanish and French.
- The privacy policy and terms describe referral codes, which are not offered yet.

## [0.9.82] - 2026-11-25

### Mac and Windows
- Whimbrel has a new look, called Thread, and everyone gets it after updating. Home is one time line of your day, and the menu bar and tray, alerts, hotkey window, Settings and the first-run screens are rebuilt in it. Topics, Automations, the Meetings list and the capture, episode and thread windows keep their layout and take Thread's colors, type and shapes.
- Thread is in the skin list. The cream look is still there as a skin named Classic (it was named Whimbrel). The first time you open this version, if you were on that cream look, you are moved to Thread once; pick Classic in Settings to go back and it stays. If you had chosen another skin, or the Slate or Sepia colors, nothing changes.
- The control for screen capture is now called Memory, with a timed pause (15 minutes, an hour or until tomorrow), in the menu bar or tray, the popup and Settings.
- The recording notice is on unless you turned it off. A setting you already changed stays as you set it.
- While a meeting records you can pause the recording and add marks to it. There is a small in-meeting window for them.
- New summaries ask the model for sources, so a line can point back to where in the meeting it came from. New recordings also store when each line ends.
- High Contrast follows your system. On the Mac, with Increase Contrast on, every screen draws in high contrast colors, whichever skin you picked. Turn the system setting off and your skin comes back; your choice is not changed. On Windows a contrast theme draws Whimbrel in that theme's colors, as it did before.
- Find opens a question on its best matches first, ignores common words, and keeps the rows already shown when you load more. An imported note is listed once, not also as its one-item episode.
- Ask keeps conversations: "Continue as a conversation" turns an answer into a conversation you can come back to.
- Settings is reorganized, with a Plan & billing section, a Plan row on the Status page, Local-only mode first in AI settings, and a search box that scrolls to the setting it finds.
- Tags and chips are readable on every skin.
- Most new strings are machine-translated (German, Spanish, French, Canadian French, Portuguese) and still need review.

### Mac
- Stop works while a detected or calendar meeting is still being saved.
- A question asked on Today with filter chips on goes to Find.

### Windows
- Right-clicking the tray icon while its popup is open closes the popup, so the menu opens.
- Narrator no longer repeats the recording time every second.
- A Stop that cancels a start before any audio is recorded leaves no meeting behind.
- A paused meeting reads Paused, not Recording, and a meeting still recording no longer shows a Recorded tag.
- Live meetings no longer lose words after Resume, sit on Resuming, leave their window open after Stop, or show the recording state twice.
- Known issue: Narrator does not read a corner alert (for example "Meeting detected" or "Question for you") when it appears, and the keyboard can't reach one until you click it. Once you click into it, Narrator reads it and Tab moves through its buttons.

### Phones
- Phone reminders are free on every plan. They run on your phone from what it last synced, so any signed-in phone gets a notification before each meeting and a morning list of the steps you owe that are due. Before, they needed Cloud. Settings → Reminders turns each kind on or off as before.

### Website
- Plus is sold at $15 a month, with updated terms and privacy pages in English, Spanish and French.
- The pricing page and the terms state a 14-day refund policy.
- The pricing and compare pages show Littlebird's monthly prices.

## [0.9.81] - 2026-11-20

### All devices
- Exclude from hosted models now treats a client's known contact addresses like the client's name. Before, an address in the text itself was checked only in the hotkey window. Now it is also checked when Whimbrel builds these requests for a hosted model: Ask, the material Ask finds, meeting summaries, titles, live questions and topic names. A known contact address is one met only in that client's material, never the address of an account you connected. It is matched as whole words, in any case, percent- or HTML-encoded, with hidden characters, or spoken ("jane at example dot com"). A question that holds the address is not sent to a hosted model: a model you run yourself answers it, or it is not answered.
  - Unlike a name, an address keeps out only the lines that hold it, not the whole meeting. In a recording that is not filed under the client, the other lines can still go to a hosted model.
  - An address spoken with extra words between its parts, or encoded another way (for example base64), is not matched.
  - If you have an excluded client, an Ask follow-up to an answer written by 0.9.80 or earlier is answered on your computer. It goes back to your usual provider after you ask that question again and Whimbrel records the new answer.
- Opening Whimbrel's library no longer fails with "database is locked" while another part of Whimbrel is writing; it waits up to 30 seconds.
- Most new strings are English only for now.

### Mac and Windows
- Whimbrel Plus: $15 a month or $144 a year, with a monthly Whimbrel AI allowance that is spent before any prepaid credit. The allowance does not roll over; a yearly plan gets it each month. Settings shows how much of this month's allowance is left and has the Plus checkout.
- A Plus account is asked once on each computer whether to use its Whimbrel AI allowance for AI features. The question shows the same data note as Settings. "Use Whimbrel AI" makes Whimbrel AI your provider (this syncs to your other devices), "Keep my current setup" changes nothing, and "Not now" asks again later. It isn't asked in Local-only mode, while a meeting records, or when Whimbrel AI is already your provider.
- The Meetings list no longer stops at the newest 200 meetings. Scrolling to the end (or Show older meetings) loads more, and the list says how many it is showing. On Windows, search looks through every meeting, not just the ones already loaded.

### Mac
- A second copy of Whimbrel (for example one in an iCloud Drive folder beside the one in Applications) no longer starts while one is running. It says "Whimbrel is already running." and Show Whimbrel brings the running copy forward. Two copies had recorded each calendar meeting twice.
- Sync now: Settings → Devices has a Sync now button, and so does the sidebar's "Sync hasn't worked" warning. The warning clears as soon as a sync works.
- A meeting with no summary (none yet, failed, refused, or kept local for an excluded client) shows Regenerate on the meeting page without opening edit mode.
- In a narrow window, Ask's provider picker becomes a menu instead of pushing the page under the sidebar.

### Phones
- The phone apps have a new look, shared with the Mac and Windows redesign. Your day is one thread: the next meeting, a Now marker, then briefs, routine runs and what already happened, each at its time.
- A meeting note shows who wrote each line. Whimbrel's lines are in their own color with a rule beside them, and "Written by Whimbrel" is said once at the top.
- Every screen was rebuilt: Today, Meetings, a meeting's summary and transcript, Ask, Topics, Routines, Settings, sign-in and the prep brief. Each was checked at the largest text size and on a small phone.
- The phones still read what your computers record. They don't record meetings.

### iPhone
- The device approval and device limit screens are easier to read, and each one says what went wrong when a step fails.
- At the largest text size, the Ask question box, the Settings pickers and a topic's step titles no longer cut off or overlap.
- "Written by Whimbrel" is machine-translated (Spanish, French, Canadian French, German, Portuguese) and still needs review.

### Android
- Ask is now on Android. Ask a question about your meetings and get an answer with its sources listed under it. A source that isn't on this phone says so. Each answer shows the model that wrote it and whose key was used. Dictation and read aloud aren't on Android yet.
- Topics is now on Android: one page per customer or project with your role, the next meeting, what you owe, what you're owed and recent items.
- The app has the same five tabs as the iPhone: Today, Ask, Meetings, Topics, Routines.
- Signing out, or having this phone removed from your account, clears every question and answer from Ask.
- A time on Today no longer breaks in the middle ("10:00 P" over "M"). At large text sizes the time sits above its card.
- Tab names stay on one line at large text sizes.
- The app no longer asks you to sign in to Google again every few minutes. The fix is on the sync service, so it did not need an app update.
- Settings shows when Whimbrel last checked for a new version and what it found.
- New Android text is in English only.

### Website
- The client controls page says that a question holding a known contact's address is not sent to a hosted model: a model you run yourself answers it, or it is not answered, and its FAQ states the limits of address matching.
- A new page explains encrypting the memory database, and the client controls page is linked from the homepage. The Spanish and French homepage and Windows download page are up to date.

## [0.9.80] - 2026-11-19

### All devices
- Client controls. A client's page (Mac, Windows, and phones through sync) has four new controls:
  - **Delete this client** shows what will be removed (linked items, possible matches left unticked, and what is left for you to check), asks you to type the client's name, then gives a receipt. The delete reaches your other devices; a phone applies deletes but can't start one. Settings → Sync shows how many devices still need to update, with "Remove this device".
  - **Keep for N months** deletes the client's material after that time. Each device asks before deleting its own copies.
  - **Export** saves the client's material to a folder you pick, and says what it leaves out.
  - **Exclude from hosted models** keeps material that names the client out of anything sent to an AI service off your device. A request that involves the client runs on a local model or is refused. Matching uses the client's name, aliases and email addresses, not a model, and is whole-word.
  Copies Whimbrel made from the client's material (routine results, profile suggestions, meeting briefs) can stay on other devices; the receipt says so. New strings are machine-translated and still need review.
- Building and sorting topics no longer fails with "database is locked" when another part of Whimbrel writes at the same moment; it now waits its turn.
- Delete this client's review is easier to read: each possible match shows the line that names the client, repeated screen captures are grouped by app and day, linked items say what they are, and the name field stays in view. If background work is running, the delete waits for it (with Cancel) instead of failing.
- A device that updates later now gets every client's settings, including Exclude from hosted models, set while it was on an older build.
- Sync no longer fails every round when the sync service answers slowly. Updates that cannot go out in one round go in the next, and the round still counts as working.

### Mac and Windows
- The memory database can now be encrypted on your computer. A copy of the database file (one in a backup, a synced folder, or another account on the same computer) can't be read without its key, which Whimbrel keeps in the Keychain on the Mac and in Credential Manager on Windows. New installs are encrypted from the first launch. An existing install stays as it is until you choose Settings → Capture & Privacy → "Encrypt the database", which encrypts at the next launch (on the Mac it offers Export everything first).
  - Encrypting asks you to create a recovery key: a recovery file with a passphrase, plus 24 words. Keep them somewhere other than this computer. If the key is lost (a new computer or a reset Keychain), a recovery screen opens the database with either one. Whimbrel never deletes or replaces a database it can't open.
  - Only the memory database is encrypted. Audio and other files are not. Phones are unchanged.
  - "Faster search (uses more memory)" gives search up to 1 GB more memory on a computer with at least 16 GB. "Check encryption speed" times search on your own data and keeps the report on your computer.
  - Delete everything also removes the database keys. API keys and sign-ins are kept.
- Background work (sync, email and topic indexing, retention) runs on its own database connection, so screens and Ask no longer wait behind it.
- Ask shows the model that actually answered, and never waits behind background model work.
- Excluding a client no longer makes Whimbrel rescan its whole library every few seconds; new items are checked as they arrive.

### Mac
- A meeting summary a model refused now says why, instead of only "No summary yet".
- A scheduled Teams meeting is recorded from the right window.
- Hiding or showing the sidebar no longer crashes the app while the "Sync hasn't worked" warning shows.
- Screen text capture can no longer freeze Whimbrel when the app in front stops responding.

### Windows
- Releases now include a native Windows on Arm installer (`Whimbrel_x.y.z_arm64-setup.exe`) beside the x64 one, and the update manifest lists it, so an Arm install updates to Arm builds. It runs without emulation; speaker separation isn't in the Arm build yet. The download page offers it ("Download for Windows on Arm") once a release carries it.
- The installers no longer include Whimbrel's developer tools, so the download and the install are smaller.

## [0.9.72] - 2026-11-14

### All devices
- Meeting summaries and Ask about a meeting use the whole transcript. The amount sent now follows the model's context window, so a cloud model reads a long meeting in one call, and a local model reads it part by part instead of dropping parts. Action items now list every commitment and request with an owner and due date when the meeting states them, and each part of a long summary knows how the one before it ended.
- Gmail and Google Calendar text now goes only to a model on your device or to an AI service whose terms say it doesn't train on your data. It's left out of what Gemini (a Google AI Studio key) and a remote or cloud Ollama model receive unless you turn that on, it never goes to OpenRouter, and TypeSafe gets none of it for now. Every OpenRouter request now asks for providers that don't store or train on data.
- The same rule now covers text Whimbrel writes from Gmail and Calendar. Routine output is held back from AI that may not receive Gmail or Calendar text. So are earlier Ask answers (in later turns and in conversation titles) and past meetings that came from Google Calendar in meeting prep. The calendar title check for TypeSafe no longer lets a meeting through after its event is renamed or removed. Whimbrel's MCP server leaves Gmail and Calendar items out of `assemble_context` unless the client's token has the `google_data` scope. Meeting Ask, the profile suggestions and speaker naming no longer send a calendar meeting's title or invitee names to an AI service that may not receive Google data, and the MCP meeting and search tools leave a calendar meeting's title, attendees and summary out unless the client has `google_data`. A calendar meeting that may be from Google Calendar is now summarized only by an AI service allowed to receive Google data (otherwise the summary fails and says so), and its summary stays out of prompts for the others. Topics built from such a meeting stay off those services too. Older answers and meetings whose source was never recorded count as Google data, so they are left out for those AI services.

### Mac
- A meeting page can send its recap to the attendees: Send recap opens a draft with the invitees ticked, an editable subject and message, and a "Sent with Whimbrel" footer. With Gmail connected it sends from your account; otherwise it opens in your mail app. The page then shows who it went to. Copy now also copies the summary as Markdown or for Slack. A recap never includes your notes or the transcript.
- Background work (embeddings, summaries, topics, profile suggestions, routines) now waits while a meeting is recording, so it no longer slows a call; Meeting Prep still runs.
- A summary meant for Whimbrel AI that a model on your Mac wrote instead (you were signed out, or Whimbrel didn't answer) now says why under the summary, with a "Re-summarize with Whimbrel" button, or "Sign in to Whimbrel" when signing in is the fix.
- Storage fixes: Free up space now says when compacting or deleting old screen captures fails instead of reporting space freed, "Not enough free disk" asks only for the space still missing, and an external exFAT or network drive no longer triggers a false low-disk warning.
- Google connectors ask for fewer permissions: Calendar asks only to manage events, and Gmail asks only to send. To keep reading Gmail, add your own Google Cloud project's OAuth client under Settings → Connectors → Advanced. Accounts connected before this keep reading until you reconnect them. Gmail and Calendar text now goes only to AI that doesn't train on it; Settings → AI has switches to allow Gemini on a billed project and a cloud or remote Ollama.
- Today, At a Glance and Upcoming now also show calendar events synced from your other computers (for example a work calendar that is only on another Mac), without duplicates, and Meeting Prep covers them. They never start a recording prompt on this Mac. Other-computer events reach the lists up to two days ahead. Core: new `whimbrel_calendar_synced_meetings` for the Windows lists to follow.
- Settings → MCP Clients has a "Gmail and Google Calendar" permission, off by default. Without it an assistant gets no Gmail or Google Calendar items, and no titles, people or summaries of meetings from Google Calendar. It needs Memory, Meetings or Transcripts as well, and clients made earlier don't have it. Meetings recorded from a Google Calendar event are marked as coming from Google Calendar.

- Removing a Google account in Settings → Connectors now asks first, then deletes that account's Gmail data or Calendar events from this Mac and revokes Whimbrel's access with Google (best effort: if you're offline the account is still removed here). Meetings you recorded are kept.

### Windows
- When a summary meant for Whimbrel AI was written by another model, a line under the summary says which model and why. It offers "Re-summarize with Whimbrel", or "Sign in to Whimbrel" when this PC is signed out. A failed re-summary keeps the summary and says why.
- Disconnecting a Google account (Gmail or Calendar) now asks first. It then deletes that account's stored mail or calendar events from this PC and revokes Whimbrel's access with Google. Whimbrel keeps the access while another of its connections on this PC uses the same address. Recorded meetings are kept.
- A meeting's summary has Copy (plain text, or Markdown and Slack from its menu) and Send recap. Send recap lists the invitees with an email address, all ticked, minus your own. You can add others and edit the subject and text. With Gmail connected it sends when you click Send; otherwise it opens a draft in your mail app. The email ends with "Sent with Whimbrel". The meeting then says who it went to: "Sent the recap to 3 people". New strings are English only.
- The pause on background work while a meeting records now uses core's shared recording signal, so core's own background work waits too. If Whimbrel quits mid-meeting, the pause lifts on its own within 10 minutes.
- Finding steps in topics and the TypeSafe topic check now also wait while a meeting records, like topic sorting already did.
- Restart now waits while a meeting is being recorded or processed, and says why. A restart at the end of a meeting had cut the recording short and thrown away the transcription that had just started.
- On a PC with an Arm processor, Whimbrel now says that Windows runs it through emulation, so transcription and summaries are slower and calls may stutter while a meeting records, and suggests Whimbrel AI for summaries. The diagnostics file shows the processor and the build.
- A summary or answer that fails because Ollama isn't running now says so, and suggests Whimbrel AI. When Ollama wasn't installed or running, a slow connection attempt was read as Ollama being too slow, and the message said the local model "didn't finish".
- Settings → About and the tray menu have "Join the Whimbrel Discord…", which opens the Whimbrel Discord invite in your browser.
- Today, Upcoming, the next-meeting card and Meeting Prep now also show calendar events synced from your other computers (for example a work calendar that is only on your Mac), without duplicates. They never prompt or record on their own; Start on one records it as a manual meeting.
- Settings → About has "Copy performance report": the last hour of Whimbrel's CPU and memory use (the app, its windows and the local model separately, every minute during a meeting), live transcription speed, snapshot and background job timings, and the PC's graphics. Numbers only, with no meeting titles, text or names; the diagnostics file from Send feedback includes it too.
- While a meeting records, background work (summaries, indexing, topics, profile suggestions and routines) waits until it ends; Meeting Prep still runs. If the PC stays short of memory (85% in use) or CPU (80%) during the meeting, the live transcript pauses and meeting snapshots slow to one every 30 seconds; the meeting is still recorded in full and transcribed afterwards.
- Gmail on the app's own Google client now asks only to send, and Calendar only for events, so Whimbrel no longer needs Google's restricted Gmail permissions. Reading mail needs your own Google Cloud project: Settings → Connectors → Advanced → "Use your own Google Cloud project". Accounts already connected keep reading until they sign in again; a send-only account says so on its row and is never polled.
- Settings → AI has two switches, both off: "My Google AI Studio project has billing on" (Gmail and Calendar text goes to Gemini only then) and "Allow Gmail and Calendar text with a cloud or remote Ollama model". The TypeSafe descriptions now say Gmail and Google Calendar items wait until TypeSafe confirms it doesn't train on them.
- Free up space (Settings → Storage) can compress recordings: "Compress all" turns each transcribed meeting's recordings into 32 kbps AAC (`.m4a`, the Mac's format), about a tenth of the size, using Windows's own encoder. Transcribe again and speaker labels still work on a compressed meeting. A meeting being recorded or transcribed is skipped, and a recording that doesn't compress cleanly is left as it was.
- Fixed: "Delete old recordings" in Free up space never found a meeting recorded on Windows.

## [0.9.71] - 2026-11-12

### All devices
- A computer that falls far behind another device's sync now catches up quickly: it saves the backlog first and builds search for those items in the background, instead of falling further behind (a Windows PC was two weeks behind a busy Mac).

### Mac
- Settings → Storage now shows how much space Whimbrel uses on this Mac, split into the database, recordings and images, speech models, the capture queue, and other files.
- Free up space (Settings → Storage) shows what each cleanup would free and runs it once: compact the database, compress all recordings, delete recordings older than 30, 90 or 180 days (transcripts, notes and summaries stay), or delete old screen captures. Your retention settings don't change.
- The database is compacted after retention runs when that gives back real space, so deleted captures free disk; "Compact Database" does it on request.
- The capture queue (screen-text.jsonl) is emptied once its captures are saved, instead of keeping every screen's text forever.
- When the disk holding Whimbrel's data or recordings has under 10 GB free, Storage says so and a notification (at most once a day) opens Free up space.

### Windows
- Settings → Capture has a Storage card: how much space Whimbrel uses on this PC, split into the database, recordings, speech models and other files.
- Free up space (Storage) shows what each cleanup would free and runs it once: compact the database, delete recordings older than 30, 90 or 180 days (transcripts, notes and summaries stay), or delete old screen captures here and on your other devices. Your retention settings don't change, and a meeting being recorded is never touched.
- The database is compacted after retention runs when that gives back real space; "Compact database" does it on request.
- When the drive holding Whimbrel's data has under 10 GB free, Storage says so and a notice (at most once a day) offers Free up space. Recording carries on.
- While another device has more to sync, the next round starts 10 seconds after the last, not a minute; each round's sync numbers go in the log.
- On a meeting recorded on another device, the action-item boxes look disabled and say why on hover, instead of looking clickable.
- Hide chat folds a skin's chat away (Show chat brings it back), and a long chat scrolls inside its own box instead of filling the page.
- Found images in the skin chat stay on screen to approve (they vanished as soon as they loaded), and an approved image shows on Today.
- Without an image search key the skin chat no longer promises image suggestions; it says an image search key in Settings → AI turns search on, or that you can add your own image.

### Android
- Whimbrel checks for a new version each time you come back to the app, and in the background every 6 hours. A new version also shows as a notification (once per version, if notifications are allowed); tap it to open Whimbrel and download it.

## [0.9.70] - 2026-11-12

### All devices
- With a Google key, a model Google won't serve to that key (such as the old default gemini-2.5-flash, refused for newer keys) is replaced with Google's current Flash model instead of failing every request.
- Long meetings summarize with a local Ollama model on slower computers. Whimbrel now waits for as long as the model keeps writing, instead of giving up after 10 minutes.
- When Google refuses to share a calendar, Whimbrel now records why: either the calendar wasn't allowed when you signed in, or Google or your organization blocks it. Gmail errors carry the same detail.
- Default AI models can no longer go stale. Each day Whimbrel reads the current default for Google, Anthropic and OpenAI from the updates server (today gemini-flash-latest, claude-haiku-5-5 and gpt-5.4-mini), and keeps its own list for when it can't. A model you never picked, including an old default, follows the current one.
- When Anthropic, OpenAI or Google says it no longer offers the model you chose, Whimbrel answers that request with the provider's current default instead of failing, keeps your choice, and never moves you to a pricier model family. Usage and budgets count the model that actually answered.

### Mac
- New: Ask about this window. Press Control-Option-Space (change it in Settings → Capture), or choose "Ask about this window…" in the menu bar, to ask a question about the window you're in. The panel says where the question will go before you send it, removes known secrets first, never reads password fields or excluded apps, and doesn't keep the window's text. This first version answers and copies; it doesn't draft or paste.
- With a Google key, Whimbrel now defaults to Google's current Flash model. The old default (gemini-2.5-flash) was retired by Google and returned errors.
- Settings → Connectors and the Schedule panel now say when Google didn't give Whimbrel access to your calendar (sign in again and allow calendar access), or when Google is blocking calendar access for the account.
- Settings → AI Providers says when a provider no longer offers the model you chose, and which model is answering for now. The Anthropic and OpenAI defaults now come from Whimbrel's shared list too (claude-haiku-5-5 and gpt-5.4-mini today).

### Phones
- A new phone shows your recent meetings first and fills in older history afterward. Until it's done, the sync line says "Older history is still loading."
- iPhone: Ask uses the current default model for your provider unless you picked one on your computer, and logs usage under the model that actually answered.

### Android
- With more than one Google account on the phone, Whimbrel renews its sign-in for the account you chose without asking you to pick an account again. A phone signed in before this update asks once more, then remembers.

### Windows
- New: Ask about this window. Press Ctrl+Alt+Space (change it in Settings → Capture), or use the tray menu, to ask a question about the window you're in. The panel says where the question will go before you send it, removes known secrets first, skips password fields and excluded apps, and doesn't keep the window's text.
- When Google keeps Whimbrel from a calendar, Settings → Connected accounts says so on that account: either calendar access wasn't allowed when signing in, with how to fix it, or Google or your organization is blocking it.
- With a Google key, Whimbrel now defaults to Google's current Flash model (gemini-flash-latest).
- Restart now no longer fails with "Failed to kill Whimbrel" when Whimbrel takes a moment to close: the update waits up to 15 seconds for it.
- When a meeting summary fails because the local model (Ollama) couldn't finish, the meeting says so and suggests Whimbrel AI or a smaller model, instead of "every model provider failed".
- Settings → AI says when a provider no longer offers the model you chose, and which model is answering for now. The Anthropic and OpenAI defaults now come from Whimbrel's shared list too.
- A stalled update download no longer stops Whimbrel from checking for updates. Each check now gives up after 30 minutes, and Send feedback's report says when Whimbrel last checked and what it found.

## [0.9.69] - 2026-11-11

### All devices
- Suggested topics get real names from your AI model (one short call each, within your spend limits), instead of a list of people's emails. Until then they show a friendlier placeholder.

### Mac
- The "Start Recording" button on the meeting alert is easier to read in light mode.
- Episode and thread summaries no longer run on the local model when "Use local model" is off.
- Today's schedule no longer shows meetings you declined or all-day events, and the day now ends at the right midnight on daylight saving change days.
- If sync stops after a sign-in problem, the Mac now retries on its own every 30 minutes and on wake, instead of waiting for a relaunch, and Settings and the sidebar say when sync stopped.
- Slides show live in the meeting view while you record. The slides toggle is now "Keep slides at full size", and says what it does.

### Windows
- Suggested topics get names written by your AI model, as on the Mac, instead of a list of the people in them. Settings → Topics says when some still wait for one.
- If sync stops after a sign-in problem, Windows now retries on its own every 30 minutes and when the PC wakes, instead of waiting for a relaunch. A brief Google outage no longer stops sync at all. Settings → Status and the sidebar say when sync stopped and how many changes are waiting.
- While you record, the slides strip sits under the notices and above the live transcript. Its toggle is now "Keep slides", with a line saying what it keeps.

## [0.9.68] - 2026-11-11

### All devices
- Phone reminders (Cloud, iPhone and Android): a notification before each meeting, and a morning list of the steps you owe that are due. Settings → Reminders sets how early, and when the morning list arrives.
- Cancelled Google Calendar meetings now disappear from Whimbrel on Mac and Windows.
- Meetings that are cancelled, declined, deleted or moved after they reach your phone now disappear there too, and a moved meeting shows only at its new time. Disconnecting a Google account hides its meetings; reconnecting brings them back. A meeting that comes back shows again.

### Mac
- Today shows your day as a timeline with a Now marker, and the Meetings tab is a compact list. Meetings are clear cards and rows that open with a click, with chips for prep, summary, action items and topic. An upcoming meeting opens its prep brief or topic. The next meeting says how soon it starts.
- Calendar sync covers the next 48 hours instead of the rest of today, so tomorrow's early meetings reach your phone before this Mac wakes. Meetings you declined are left out.

### Android
- The update prompt's Download now gets the newest app file directly, instead of a release page that may not have one.

### Windows
- A meeting's action items show their full text, wrapped onto more lines, instead of a short box you had to scroll inside.
- When a Google Calendar or Gmail sign-in expires, Whimbrel says which account on every page and in Settings, with a Sign in again button that opens Google at that account. A brief outage at Google no longer reads as an expired sign-in.
- Background summaries go easier on laptops. With "Use local model (Ollama)" off, they no longer run on Ollama just because it's running. Activity summaries now wait until the PC is plugged in and you've stepped away, as on the Mac.
- The app log records this PC's memory, cores and power, and every 5 minutes how much CPU and memory Whimbrel and Ollama use, with no content and no other programs' names. Send feedback's report includes the same facts, so a slow PC can be diagnosed from it.
- Meeting Prep's "Prep ready" and "Prep failed" lines in Routines show in your language.
- Calendar sync covers the next 48 hours instead of the rest of today, so tomorrow's early meetings reach your other devices before this PC wakes.
- Meetings you declined are no longer synced to your other devices, so phones won't remind you about them.
- Today's schedule is a timeline: one card per meeting, earlier ones included, on a line with a "Now" marker that moves through the day. Each card shows the time range, how many people, and chips for Prep ready, Summary, action items and the topic; click a card or chip to open it. The Meetings list groups meetings under Today, Yesterday and the day, with the time and length beside each one and the same chips. The schedule also refreshes after each calendar sync.

## [0.9.67] - 2026-11-10

### Mac
- Whimbrel AI offers Claude Opus 5.5, Sonnet 5.5, Haiku 5.5 and Fable 5.2, and its model list now comes from Whimbrel's server, so it stays current. Settings → AI Providers has Refresh Models on the Whimbrel AI card. With no model chosen, Whimbrel AI uses Sonnet 5.5.
- Meeting prep briefs show up wherever you look. A brief prepared on your other Mac appears on Today after a sync and posts "Prep ready". Today and Upcoming rows with a brief have a "Prep ready" chip that opens it. The menu bar's next meeting and the meeting-start pop-up have "Open brief". The pop-up's buttons now sit on their own row, and it shows the Whimbrel icon.
- When Meeting Prep can't write a brief (no model available, or an answer it can't read), the run shows as failed in Routines with the reason, once per meeting.

### Windows
- Whimbrel AI offers Claude Opus 5.5, Sonnet 5.5, Haiku 5.5 and Fable 5.2, and its model list now comes from Whimbrel's server, so it stays current. Settings → AI has Refresh Models.
- When Meeting Prep can't write a brief, the run shows as failed in Routines with the reason, once per meeting.

## [0.9.66] - 2026-11-10

### Mac
- Settings → AI Providers has Whimbrel AI: buy credit and use Claude models without your own key. You pay what you use plus 30%, and it stops when the credit runs out.

### Windows
- Settings → AI has Whimbrel AI: buy credit and use Claude models without your own key. You pay what you use plus 30%, and it stops when the credit runs out.

## [0.9.65] - 2026-11-09

### Mac
- Settings → Sync & Devices has a card for the phone apps' beta, with a QR code to scan with your phone. If Upgrade or Manage subscription can't reach Stripe, the message now shows right under those buttons.
- Settings → Your data can keep an Obsidian vault up to date: each topic's page, its people, organizations and meetings, with your own notes kept. This Mac also publishes its topic pages for your phone's Topics tab.

### Windows
- Settings → Sync & Devices has a card for the phone apps' beta, with a QR code to scan with your phone. If Upgrade or Manage subscription can't reach Stripe, the message now shows right under those buttons.
- Settings → Capture & Privacy can keep an Obsidian vault up to date: each topic's page, its people, organizations and meetings, with your own notes kept. This PC also publishes its topic pages for your phone's Topics tab.

### iPhone
- A Topics tab shows each topic's page, built by Whimbrel on your computer.

### All devices
- After you cancel Cloud, Sync & Devices says "Cloud ends <date>. It won't renew." instead of "Cloud until <date>".

## [0.9.64] - 2026-11-09

### Mac
- Settings → Sync & Devices shows your plan. On the free plan (one computer and one phone) you can upgrade to Cloud for unlimited devices, $5 a month or $50 a year plus tax, in Stripe's checkout in your browser; on Cloud, Manage subscription opens Stripe. A Mac stopped at the device limit can upgrade from there and joins once the payment goes through. Translated into German, Spanish, French and Portuguese.

### Windows
- Settings → Sync & Devices shows your plan. On the free plan (one computer and one phone) you can upgrade to Cloud for unlimited devices, $5 a month or $50 a year plus tax, in Stripe's checkout in your browser; on Cloud, Manage subscription opens Stripe. A PC stopped at the device limit can upgrade from there and joins once the payment goes through.

## [0.9.63] - 2026-11-09

### Mac
- Fixed: on macOS 27, Today kept saying "No calendar connected" and Upcoming filled in only minutes after launch. Whimbrel now trusts the calendar access you granted, refreshes the moment it has it, and shows each Google account's meetings as soon as that account syncs. If Upcoming stays empty, grant Calendar once in Settings → General.
- Fixed: with no named topics, the Topics tab shows a centred "No topics yet" with how many suggested topics are waiting and a button to Settings → Topics.

### Windows
- Fixed: Today's Upcoming filled in only minutes after launch; it now updates as soon as the calendar syncs, and says when the calendar can't sync (an expired Google sign-in, say) instead of looking empty. In skinned layouts it sits after the schedule, as on the Mac.
- Fixed: with no named topics, the Topics tab shows a centred "No topics yet" with how many suggested topics are waiting and a button to Settings.

### All devices
- The Topics list opens faster: it reads your upcoming meetings once instead of once per topic.

## [0.9.62] - 2026-11-09

### Mac
- Whimbrel now notices meetings in Chrome, Edge, Arc and Brave, not only Safari. It needs the Accessibility permission.
- Excluded sites are now also skipped in Chrome, Edge, Arc and Brave. Before, their pages could still be read from the screen.
- Settings → Topics: name the customers, products, projects and subjects you care about, with other names they go by, and Whimbrel files your email, meetings, calendar and screen activity under them. It also suggests topics it finds.
- Optional: with a TypeSafe key, Whimbrel can ask TypeSafe to sort items that don't name a topic outright (Settings → AI).
- Screen activity summaries wait until the Mac is plugged in and idle, like email summaries, as on Windows. Activity is still recorded as it happens.
- Topics: a page per topic with the next meeting, what you owe, what's owed to you and recent activity. Open it from Today, a meeting, its prep brief, a search that names the topic, or the menu bar.
- Steps are found by your local model; with a TypeSafe key you can switch that to TypeSafe (Settings → Topics).
- Today has an Upcoming section under the schedule: your meetings for the next 7 days, by day, with how many people are invited and each meeting's topic. It shows the first 2 days with meetings; "Show the rest of the week" opens the rest, and Whimbrel remembers your choice on this Mac.

### Windows
- Meeting snapshots skip a slide that is the same as the last one saved, and narrow strips of the call window when nothing is shared, as on the Mac.
- Settings → AI has a "Sync to devices" switch under each API key, as on the Mac. It's off until you turn it on, and a key moves only between devices that have it on.
- While a meeting records, Windows transcribes it in pieces cut where someone pauses, as the Mac does, instead of every two minutes. Fewer words are cut off, silence is no longer sent to the transcriber, and the transcript is ready sooner after the meeting ends.
- The meeting page shows a live transcript while you record, as on the Mac. It is provisional, about a minute behind, and replaced by the full transcript after the meeting. The live text stays on your PC. Settings → Meetings → "Live transcript during meetings" turns it off and deletes it.
- Settings → Topics, as on the Mac: name the customers, products, projects and subjects you care about, with other names they go by, and Whimbrel files your email, meetings, calendar and screen activity under them. It also suggests topics it finds.
- Optional: with a TypeSafe key, Whimbrel can ask TypeSafe to sort items that don't name a topic outright (Settings → AI). The key stays on this PC.
- The meeting page has an Ask bar, as on the Mac. Ask about the meeting while it records, from the transcript so far, or after it from the full transcript. Answers cite transcript lines, and three quick questions are built in: "Make me sound smart", "Bring me up to speed" and "Did anyone ask me a question?". Answers aren't saved.
- If Whimbrel keeps closing right after it starts, it now stops retrying after six tries, saves a diagnostics report (email addresses and meeting titles removed) and offers to email it, since Send feedback can't be reached.
- Topics, as on the Mac: a page per topic with the next meeting, what you owe, what's owed to you and recent activity. Open it from the Topics tab, Today, a meeting, its prep brief, a search or question that names the topic, or the tray.
- Steps are found by your local model; with a TypeSafe key you can switch that to TypeSafe (Settings → Topics), where you can also list the names you go by.
- Today looks ahead: an Upcoming section lists the next 7 days' meetings by day, with each meeting's topic.
- Fixed: Settings → AI no longer shows the "Pick where AI runs" panel for a moment and then jumps to the model picker on a PC that already has a model.

### All devices
- Topics you name, and how items were sorted, reach your other devices.
- Steps, their state, your role on a topic and the names you go by reach your other devices.
- Ask reads your email: a question about something said in an email finds that message and cites its thread, even before the thread has a summary.
- Ask finds what you asked about in plain questions. Keyword search now matches any of your words, best matches first, so a question asked in ordinary words finds the meeting line or capture it is about. Search in the Library shows more results, best matches first.

## [0.9.61] - 2026-11-08

### Windows
- Fixed: on Windows on Arm laptops, Whimbrel closed a few seconds after every launch. Microsoft's Vulkan compatibility layer crashed it when transcription first used the GPU; Whimbrel now skips that layer. If the transcription speed check ever closes the app again, it isn't run again.

## [0.9.60] - 2026-11-07

### Mac
- Away Mode: turn it on in Settings → Meetings and Whimbrel joins the Zoom meetings you can't make, muted with the camera off, records them and posts a short note in the meeting chat.
- The Settings page in the main window is now a Status page: sync, AI, storage, updates and routines at a glance, each opening where it's changed.
- Settings → Devices links to the iPhone and Android beta sign-up.

### Windows
- Settings opens on a Status page: sync, AI, storage, updates and routines at a glance, each opening where it's changed.
- Settings → Sync & Devices links to the iPhone and Android beta sign-up.

### Android
- "Update available" appears when a newer release is out, with a link to the release page.

### All devices
- The Whimbrel phone app for iPhone and Android is in beta. Request to join at whimbrelapp.com/mobile-beta.

## [0.9.59] - 2026-11-06

### Android
- Whimbrel for Android, early access: read your meetings, transcripts, summaries and routines on your phone. Install it from the release page in your phone's browser; later releases update it in place.
- The phone keeps its sync sign-in across restarts and doesn't stop syncing to ask for your Google account.
- The Whimbrel logo is the app icon.

### Mac
- Settings → Devices shows "Changes waiting to send" when this Mac's changes have been waiting more than an hour to reach your other devices.
- A meeting window that's open when another device forgets its meeting now says the meeting is no longer available.
- Fewer near-duplicate screen captures: a strip of the call window is no longer saved when nobody is sharing a screen.

### Windows
- Settings shows one section at a time (General, Profile, Capture & Privacy, Meetings, AI, Sync & Devices, Connectors), as on the Mac.
- Clicks such as Dismiss respond at once instead of waiting behind meeting summaries.
- Error messages and the Ask button point to Settings → AI, the section's new name.
- The "Routines run on" choice is ready when you open Automations, and the Routines card no longer says "this PC" when another device runs them.

### All devices
- Dismissing or adding a suggested profile fact resolves it on every device.
- Forgetting a meeting reaches your other devices sooner, and a forget, routine run or other change sent late is no longer missed by a device that already synced past it.
- The iPhone catches up faster on its first sync.
## [0.9.58] - 2026-11-05

### Mac
- "Forget meeting" now removes the meeting from all your devices and from the sync server, including its transcript, notes, summary, speaker names and live alerts. The same goes for deleting a meeting from the Library or the Meetings list, and for "Delete meetings without audio" in Settings → Retention. Retention by age still removes meetings only on the device where it runs.
- A meeting forgotten on another device disappears from this Mac at the next sync, and its recordings are deleted.

### Windows
- "Forget meeting" removes the meeting from all your devices, as on the Mac. A meeting forgotten on another device disappears at the next sync, and its recordings are deleted.

## [0.9.57] - 2026-11-05

### Mac
- Speaker names: Whimbrel names meeting speakers from the calendar invitees, remembers voices, and lets you fix a name from a menu. Names sync across your devices.
- Monthly AI budgets per provider, counted across all your devices. You get a notice at 80% and 100%; at 100% Whimbrel stops using that provider and falls back to others, Ask included. You can raise a budget any time.
- Trim a recording: cut a meeting at a time you pick, for example at 1:05 when you know it ended there.
- "Still in a meeting?": when a recording keeps going after the talking stops, Whimbrel asks before ending it.
- Meeting Prep briefs you can see: a banner and a sheet when a brief is ready, "Open brief" in Routines, and "Prep brief" on the meeting page. Each meeting in a recurring series gets its own brief (iPhone too).
- When every AI provider fails, Whimbrel says why: the Ollama model isn't installed, Ollama isn't running, or no provider is set up. A failed automatic summary shows the reason.
- When the Ollama model you use isn't installed, Whimbrel uses an installed one in the background and says so in Settings. Your choice is kept and doesn't sync.
- Long participant lists are collapsed (iPhone too).
- The question-alert email is sent only when you're away (Away Mode on, or 5 minutes idle).

### Windows
- Speaker names, monthly AI budgets, trim, and "Still in a meeting?", as on the Mac. Browser calls get the "Still in a meeting?" question too.
- A recording stops when the PC goes to sleep, instead of counting the sleep as meeting time.
- When every AI provider fails, Whimbrel says why, and it uses an installed Ollama model when the one you use isn't installed.
- Each meeting in a recurring series gets its own prep brief.
- Fixed a "file not found" error at the end of a recording.

## [0.9.56] - 2026-11-04

### Windows
- Send feedback attaches a diagnostics bundle (logs with personal details removed) and opens it in File Explorer, so it's easy to attach to an email.
- A meeting whose summary failed says why.

## [0.9.55] - 2026-11-04

### Mac
- Ask answers in a live meeting no longer overlap. An answer could spill past its card when the window offered it no width.

### Windows
- Routing, retention, prompts, routines and hidden episodes now sync with your Mac.
- A meeting opened from Today, Library or Ask shows its full page, with its stage, why a summary failed and Transcribe again. It no longer says recording arrives in a later version.
- Updater and Tauri updated (Tauri 2.12.5, updater 2.14.1).

### All platforms
- Dependency updates that clear security alerts (candle 0.11, zod 4.6.7).

## [0.9.54] - 2026-11-04

### Mac
- A meeting Ask answer no longer hides under its Copy buttons. The first answer in a meeting could show one word per line with nothing to scroll.
- Two more ready buttons beside "Make me sound smart" in a meeting: "Bring me up to speed" and "Did anyone ask me a question?". The second looks for your name and the other names in Settings → Profile.
- Settings → Routines shows which device chose where routines run, and when, so a change nobody meant to make is easy to spot.

### Windows
- Your profile now syncs with your Mac. The first sync takes the Mac's profile, so the PC can't blank it.

## [0.9.53] - 2026-11-04

### Mac
- Every German, Spanish, French and Portuguese string in the app has been checked by hand, and about 350 read better: German is formal throughout, Spanish uses Latin American wording, and French and Canadian French each use their own terms. The Routines tab is now translated, and "models available", "other devices" and "pending approvals" use the right plural in every language.
- Settings → Your data now says when the update check really runs: when the app starts, then once a day. Only the random identifier it sends changes weekly.

### Website
- The changelog page now shows these release notes, written for people who use Whimbrel, instead of a list of code changes.
- People who register get a short personal note the next day with a quick start guide, in the language they signed up in. Every email has a link to choose whether to get product news, and product news now needs a confirmed opt-in.

### Windows
- Whimbrel now listens for questions someone asks you during a meeting it is recording, and shows them with a draft answer from your memory, on this PC and your other devices. Turn it on in Settings → Meetings once your name is in Settings → Profile.

## [0.9.52] - 2026-11-04

### Mac
- New Settings → Capture & Privacy → Your data: what Whimbrel keeps on this Mac and how much space it takes, every way data can leave your computer and whether each is on here, and what hosted models cost you in the last 30 days.
- Export everything writes your meetings with their transcripts, screen text, email, calendar, conversations, routines and topics to a folder you can read without Whimbrel.
- Delete everything on this Mac removes the database, the data folder, and this Mac's recordings and slide images, and can delete your sync account in the same step. Settings, keys and downloaded models stay. The deletion runs as Whimbrel restarts, so nothing is removed while the app has it open.
- Screen capture can skip sites you list in Settings → Capture, including their subdomains. The list syncs to your other devices.
- The menu bar shows a plain dot while only activity capture is running.

### Windows
- When another of your devices hears someone ask you something in a meeting, this PC now shows it too: a popup with Open meeting, and a "Questions for you" section on the meeting page. Turn it off in Settings → Meetings.

## [0.9.51] - 2026-11-03

### Mac
- Whimbrel now warns you while a meeting is recording if it has heard nothing for 3 minutes, with a notification (tap it to open the meeting) and a banner on the meeting page that goes away when sound returns. It never stops the recording by itself.
- Question alerts are tidier. The alerts on a meeting page keep updating for 30 minutes after it ends, so a late draft or an alert from another device shows up without reopening it. Your own microphone no longer counts as room audio once the other side has been heard, tapping an alert from another device opens its meeting, a source cited twice shows once, and the Spanish and Portuguese "asked at" wording reads better.

## [0.9.50] - 2026-11-03

### Mac
- A meeting you deleted that came from another of your devices now comes back when that device syncs it again, instead of being silently dropped. Old meetings from before August are no longer copied a second time.
- Meetings that ended up with no transcript no longer fail quietly. A failed transcription now says so on the meeting and is logged, a recording with no speech says "No speech detected" and still offers Transcribe again, and a recording cut short by a quit or crash is transcribed on the next launch.

## [0.9.49] - 2026-11-03

### Mac
- Whimbrel can tell you when someone in a meeting asks you something, with a notification and a draft answer from your memory, and can email it to your own Gmail. The meeting page lists these under "Questions for you"; turn it on in Settings → Meetings once your name is in Settings → Profile.

## [0.9.48] - 2026-11-02

### Mac
- Ask works with nothing set up. The empty Ask screen offers a small model, about 1.9 GB, that runs on this Mac with no account. Answers are slower and plainer than a hosted model's. Anything you've set up yourself comes first, and Settings → AI Providers can remove it.
- Meeting summaries read about twice as much of a long meeting at a time, so they see more context and take fewer model calls. Local Ollama summaries now ask for the same larger context window as Ask.
- Meeting Ask answers are formatted (headings, lists, bold) and selectable while the live transcript updates. Copy puts the answer on the clipboard as Markdown, or Copy as plain text without it.
- New "Make me sound smart" button in the meeting Ask bar: a quick read of where the meeting is, the key points, where it touches your profile, and two or three things you could say next. Typing the phrase works too.

### Windows
- Ask works with nothing set up. The empty Ask screen offers a small model, about 1.9 GB, that runs on the PC with no account; a key or Ollama still comes first. It uses the graphics card where there is one, and Settings → AI & routing can remove it.
- Meeting summaries read about twice as much of a long meeting at a time.

## [0.9.47] - 2026-11-02

### Mac
- A short "Room audio only" copy of a calendar meeting is now grouped with the recording from the Mac that was in the call, instead of showing as a second meeting.
- Settings → Clean up duplicate meetings no longer loses transcripts. A meeting synced from another device could arrive twice, with its transcript on only the older copy, and the cleanup deleted that copy. It now moves the transcript, slides and action items to the copy it keeps.
- A recording with no speech, notes or slides no longer gets a summary. The model was being asked to summarize nothing, and it wrote one from your profile instead (the 10/30 "Quick Debrief").
- A calendar meeting now starts recording on its own only on a Mac that's in the call: its microphone is in use and it's playing audio. Another Mac in the room keeps the prompt without a countdown, and Start still works there. This now applies to Google Calendar events too.
- Search and Ask leave out copies of a call recorded on more than one device, unless only a copy has the match.
- A meeting split into two by a restart, crash or early stop can be merged back: Meeting options › Merge with previous meeting, when the earlier one has the same title and ended under 10 minutes before. The merged meeting is transcribed and summarized again.

### iPhone
- Search and Ask leave out copies of a call recorded on more than one device.

### Windows
- Search and Ask leave out copies of a call recorded on more than one device.
- While the device list is loading, a PC that isn't the primary waits instead of running routines alongside the primary. The daily profile suggestions wait too.

## [0.9.46] - 2026-11-01

### Mac
- Only the primary device runs routines now. Other Macs ran them too unless Settings → Devices had been opened since launch. While the device list is loading, a Mac that isn't the primary waits.
- The "Better transcripts" offer now appears on Today, not only in Library.

### Windows
- An optional reminder to tell people you're recording, with wording you can copy, in Settings → Meetings. It's off by default. The consent note sits beside it and on the Record a meeting card.
- Import on the Meetings tab brings in transcripts (.vtt, .srt, .txt, Otter's text export) and a Granola CSV as meetings, and a folder of Markdown as searchable notes. Repeats and meetings already recorded here are skipped, and one import summarizes its newest 25 meetings. Regenerate now works on imported meetings and ones synced from the Mac.

## [0.9.45] - 2026-11-01

### Mac
- If sync fails or sticks for two hours, the sidebar says so.
- A device far behind now catches up about six times faster, with a short break between rounds so the app stays free.

### Windows
- New installs get better transcripts. Whisper now runs on the graphics card where there is one, which makes it several times faster, and a PC fast enough for it is offered a larger model, about 574 MB. Settings → Meeting models has the same Quality setting as the Mac: Automatic, Better or Fast. Audio stays on the PC.
- Existing installs keep their model and see one offer in Library, which can be dismissed. Past transcripts don't change.

## [0.9.44] - 2026-11-01

### Mac
- A new install opens on one screen asking for the microphone and system audio. Calendar, Accessibility and Notifications are now asked for when you first use what needs them.
- Models download in the background instead of behind a prompt, with progress in the sidebar. Keyword search works meanwhile.
- Every model download is now checked against a known hash before it is installed.
- New installs get better transcripts. On macOS 26 or later Whimbrel uses Apple's on-device speech engine; on older Macs fast enough for it, Whimbrel offers a larger model, about 574 MB. Audio stays on the Mac with either one.
- Existing installs keep their model and see one offer, which can be dismissed. Past transcripts don't change.
- Settings → Transcription has a Quality setting: Automatic, Better or Fast. A model file you chose yourself still wins.
- A new setting, off by default, reminds you to tell people you're recording, with wording you can edit and copy. A note about consent rules now appears on the first-run screen.
- Bring in what you already have: `.vtt`, `.srt` and `.txt` transcripts, Otter text exports and a Granola CSV as meetings, and a folder of Markdown as searchable notes. One import summarizes its newest 25 meetings.
- The default skin's greeting and section headers now follow your language, on Mac and Windows. They stayed in English before.
- A meeting that ends while models are still downloading now waits for them and is transcribed, instead of failing.

### Windows
- The whole app now follows your language: Spanish, French, German, Brazilian Portuguese, and British, Canadian and Australian English. The translations are AI-generated and still being reviewed. Meetings in other languages are transcribed as spoken (#475, #476, #477, #485, #486).
- Meeting and search models download in the background at first launch, with progress at the foot of the sidebar. Keyword search works meanwhile. Before, both waited for Settings → Meeting models and Settings → Semantic search.

## [0.9.43] - 2026-10-31

### Languages
- Whimbrel now speaks Spanish, French (Canada and France), German and Brazilian Portuguese, plus British, Canadian and Australian English. The translations are AI-generated and still being reviewed (#464, #469, #471).
- New settings: Language, and "Write notes and summaries in", which applies to notes, summaries, Ask answers and Away follow-ups (#464).
- Meetings in other languages: turn on "I have meetings in other languages" to have each meeting's language detected and transcribed as spoken, with a per-meeting "Transcript language" menu. Uses an optional larger model (#464).
- Search now understands 50+ languages, so a Spanish question finds an English meeting. On first launch Whimbrel downloads a new search model of about 470 MB and rebuilds its search index in the background; until that finishes, Ask and semantic search find less, and keyword search works as usual. The model is no longer bundled in the Mac app (#467, #468).
- Slides and windows are read in their own language (#464).

### Mac
- Back-to-back meetings no longer merge into one recording: Whimbrel splits at the next meeting's start, with a "Keep together" option (#463).
- A Join button in the meeting-start pop-up opens Zoom, Teams, Google Meet and Webex (#462).
- Away Mode is shown as "Beta coming soon" until it can join meetings. Its old switch only kept the Mac awake, so that setting is cleared (#473).

### Windows
- The language setting, the shell and Settings are translated; the rest of the app follows (#465, #470, #472).

### iPhone
- Strings are translated, with a Language row and the "Write notes and summaries in" picker. Read Aloud speaks in the output language (#464).

### Sync service
- Superseded copies of a row are now removed as devices push, which keeps sync small (#461).

## [0.9.42] - 2026-10-30

### Sync service
- Syncing no longer stalls when many rows are waiting for a related meeting. Those lookups are batched and time-limited, which fixes the iPhone's "Couldn't sync" timeouts (#457).
- Opening the database from two places at once (the app, its background work, the MCP server) no longer fails occasionally (#455).

### Windows
- With two Google accounts connected, shared calendar events are no longer re-saved on every poll; events are merged across accounts once per poll, today only (#458).

### iPhone
- Ready for TestFlight: new bundle ID `com.mpointer.whimbrel.mobile`, a privacy manifest, and the version now follows the Mac and Windows apps (#459).

## [0.9.41] - 2026-10-30

### Mac
- Meeting audio and slide images now live in one media folder, which you can put on another drive (Settings → Retention). Audio is compressed after 30 days and slide images become thumbnails after 30 days; deleting old audio is off until you turn it on (#451).
- A per-meeting "Keep media" switch keeps a meeting's full recordings and images (#451).
- Slide snapshots are saved as HEIC and repeated frames are skipped (#451).
- Skins you make on the Mac now sync to your other computers, and skins from them appear on the Mac (#450).

### Windows
- Skins sync with the Mac (#450).

## [0.9.40] - 2026-10-29

### Mac
- Profile suggestions disappear as soon as you press Dismiss or Add (#447).
- Updated sign-in screens for device limits, swapping devices, the waitlist, fresh start and delete. They appear once the server rollout is done (#446).

### Windows
- Send Feedback in Settings, About and in the tray opens an email to the Whimbrel team with your version filled in (#442).
- Check for Updates is in Settings, General (#445).

### iPhone
- Updated sign-in screens, and you can approve devices from the iPhone (#446).

## [0.9.39] - 2026-10-29

### Mac
- Check for Updates in Settings and the app menu (#443).

### Windows
- Make and refine skins by chat (#433).
- Rename, delete, export and import skins (#434).
- Skins sync between your devices (#438).
- Skin commands for turns, images and keys (#432).

### iPhone
- Ask on the phone (#435).
- New Whimbrel app icon (#431).

### Website
- Contact address is hello@whimbrelapp.com, and the app has Send Feedback (#439).
- The privacy policy lists the gmail.send permission (#440).
- Failed email sends are now logged with the reason (#429).

### Sync service
- Skin rows now sync between devices (#436, #437).
- Cheaper models are tried first, and there is a new way to add your own key (#428).

## [0.9.38] - 2026-10-29

### Windows
- Meeting snapshots arrive on Windows: slides and faces are captured, and you get snapshot folders and two new settings (#413, #414, #416, #417).
- A Slides strip in meetings, with snapshot settings (#419).
- A privacy exception for snapshots, a way to open the folder, and a manual pass (#421).

### Website
- The changelog keeps its full history (#422).
- Removed the Kestrel rename notice from the download pages (#425).

## [0.9.37] - 2026-10-28

### Mac
- Sign-in tokens are saved more reliably in the Keychain (#423).

### iPhone
- Sign-in tokens are saved more reliably in the Keychain (#423).

## [0.9.36] - 2026-10-28

### Mac
- Fixed a menu-bar label loop that froze recordings on macOS 26 (#418).

### Windows
- Slides appear in summaries, search and Ask. Forget removes the snapshot folder (#411).

### Website
- The changelog and the update link now point to the public Whimbrel repository (#415).

## [0.9.35] - 2026-10-28

### Mac
- New Whimbrel menu-bar icon (#399).
- The data folder moves from Application Support/Kestrel to Whimbrel (#404).
- Away Mode: Whimbrel attends the Zoom meetings you skip (#405).

### Windows
- Tray icons now use the Whimbrel mark (#400).
- The crash supervisor stays in place after an update (#403).
- The data folder moves to %LOCALAPPDATA%\Whimbrel\data (#406).

### Website
- The privacy policy covers Google data, and terms of service are at /tos (#401).

## [0.9.34] - 2026-10-27

### Mac
- The Whimbrel icon and wordmark appear at the top of Today (#397).

### Windows
- Installing Whimbrel removes the old Kestrel install (#396).

## [0.9.33] - 2026-10-27

Kestrel is now Whimbrel. The app, its icon and its installer carry the new name. Recordings, transcripts, settings, API keys and sync enrollment carry over.

### Mac
- The update installs Whimbrel.app next to Kestrel.app, then removes the old app.
- If you installed the crash-restart LaunchAgent, run `apps/macos/scripts/install-launch-agent.sh /Applications/Whimbrel.app` again.

### Windows
- The installer is now `Whimbrel_0.9.33_x64-setup.exe`. It replaces the Kestrel install in place.
- New Whimbrel app icon (#392).

### Website
- New Whimbrel app icon, favicon and share image (#390).

## [0.9.32] - 2026-10-25

### Windows
- A recording stranded by a quit or crash is kept (#384).
- Whimbrel links a recording stranded by a crash back to its meeting (#386).

## [0.9.31] - 2026-10-24

### Mac
- Recording safeguards: a check-in prompt, a 6 hour cap, disk limits, smaller 16 kHz mono audio, and protection when the app quits or crashes (#382).

## [0.9.30] - 2026-10-24

### Mac
- Rejoining a dropped call continues the same meeting (#379).

### Website
- Whimbrel now lives on whimbrelapp.com, with a new look, the open-source licence and a new pricing model (#373, #374, #375, #377).

## [0.9.29] - 2026-10-23

### Mac
- Meeting snapshot fixes (#368).

### Windows
- Skins: load and apply them, choose from a gallery in Appearance, and six new layouts for Today (#362, #363, #364).

## [0.9.28] - 2026-10-22

### Mac
- Meeting snapshots: Whimbrel saves slides and faces shown during a call (#365).

## [0.9.27] - 2026-10-22

### Mac
- Settings no longer freezes when a skin change rebuilds it (#353).
- A meeting on two connected calendar accounts appears once (#354).

### Windows
- A meeting on two connected calendar accounts appears once (#354).

## [0.9.26] - 2026-10-22

### Mac
- The Daily Brief's Today line lists only today's meetings (#350).

## [0.9.25] - 2026-10-22

### Mac
- Make a skin by talking to Whimbrel (#343).
- Skin fixes: an Appearance caption, and a live Ask survives a skin switch (#336).
- The updater accepts a renamed app and installs it at the new path (#344).

### Windows
- Today refresh and schedule card (#334).

### Website
- Automatic deploys, welcome and lead-alert email, and a changelog page (#335).
