// Where the one Ask bar is drawn and what it asks about. The Mac's `WhimbrelTab.pinnedAsk` (WhimbrelShellView.swift) is the same rule.
// P1, one entry point: the bar is pinned at the foot of every main screen, and a question from it always starts a new conversation.
// A topic page asks about its topic; every other screen asks about everything (under the People, Apps and Dates chips that are
// showing; see `askTarget`). Settings has no bar. The bar steps aside where the screen draws a composer of its own, so two never stack.

import type { TabId } from "../../tabs";
import type { ConversationView } from "../../conversations/nav";

export interface PinnedAskInput {
  tab: TabId;
  /** The topic the Topics tab shows, or null on its list. */
  topic: { id: number; name: string } | null;
  /** What the Conversations section shows: a page or a draft has its own composer. */
  conversation: ConversationView;
  /** The live meeting screen is showing (its own Ask). */
  liveShown: boolean;
  /** A screen has put its own title in the header: the finished note (its own Ask). */
  screenTitle: string | null;
}

export type PinnedAsk = { topic: { id: number; name: string } | null };

/** What the bar does here, or null where it is not drawn. */
export function pinnedAsk(input: PinnedAskInput): PinnedAsk | null {
  if (input.tab === "settings" || input.liveShown || input.screenTitle) return null;
  if (input.tab === "conversations" && input.conversation.kind !== "list") return null;
  return { topic: input.tab === "topics" ? input.topic : null };
}
