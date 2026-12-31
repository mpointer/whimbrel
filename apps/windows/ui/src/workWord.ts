// The word the person chose for the work they track (issue 1403): one helper picks the whole sentence, because a word cannot be
// dropped into a translated sentence. The same words, keys and fallbacks as the Mac's WorkWord. With the client threads switch
// off a stored or synced word changes nothing.

import type { WorkWord as StoredWord } from "./generated/types";
import { t } from "./l10n";

/** The listed words, in the order Settings offers them. */
export const LISTED_WORDS = ["client", "customer", "project", "engagement", "product", "matter", "case", "account"] as const;
export const CUSTOM_WORD = "custom";

export interface WorkWord {
  /** One of LISTED_WORDS, or "custom". */
  word: string;
  one: string;
  many: string;
  /** The client threads switch. */
  on: boolean;
}

/** Unset, a word this build does not know, or an own word with nothing for many: "Clients". */
export function workWord(stored: StoredWord | null, on: boolean): WorkWord {
  const one = stored?.one.trim() ?? "";
  const many = stored?.many.trim() ?? "";
  if (!on || !stored) return { word: "client", one: "", many: "", on };
  if (stored.word === CUSTOM_WORD && many) return { word: CUSTOM_WORD, one, many, on };
  return { word: (LISTED_WORDS as readonly string[]).includes(stored.word) ? stored.word : "client", one: "", many: "", on };
}

/** The word for many: the tab's name, and a choice in Settings. */
export function manyTitle(w: Pick<WorkWord, "word" | "many">): string {
  switch (w.word) {
    case "customer":
      return t("Customers");
    case "project":
      return t("Projects");
    case "engagement":
      return t("Engagements");
    case "product":
      return t("Products");
    case "matter":
      return t("Matters");
    case "case":
      return t("Cases");
    case "account":
      return t("workWord.accounts");
    case "custom":
      return w.many;
    default:
      return t("Clients");
  }
}

/** "Clients and topics". */
export function workHeading(w: WorkWord): string {
  switch (w.word) {
    case "customer":
      return t("Customers and topics");
    case "project":
      return t("Projects and topics");
    case "engagement":
      return t("Engagements and topics");
    case "product":
      return t("Products and topics");
    case "matter":
      return t("Matters and topics");
    case "case":
      return t("Cases and topics");
    case "account":
      return t("Accounts and topics");
    case "custom":
      return t("{many} and topics", { many: w.many });
    default:
      return t("Clients and topics");
  }
}

/** "Show only this client". An own word names the row instead, which works with any word. */
export function showOnlyTitle(w: WorkWord, name: string): string {
  switch (w.word) {
    case "customer":
      return t("Show only this customer");
    case "project":
      return t("Show only this project");
    case "engagement":
      return t("Show only this engagement");
    case "product":
      return t("Show only this product");
    case "matter":
      return t("Show only this matter");
    case "case":
      return t("Show only this case");
    case "account":
      return t("Show only this account");
    case "custom":
      return t("Show only {name}", { name });
    default:
      return t("Show only this client");
  }
}

/** "Clients could not be loaded." */
export function workLoadError(w: WorkWord): string {
  switch (w.word) {
    case "customer":
      return t("Customers could not be loaded.");
    case "project":
      return t("Projects could not be loaded.");
    case "engagement":
      return t("Engagements could not be loaded.");
    case "product":
      return t("Products could not be loaded.");
    case "matter":
      return t("Matters could not be loaded.");
    case "case":
      return t("Cases could not be loaded.");
    case "account":
      return t("Accounts could not be loaded.");
    case "custom":
      return t("{many} could not be loaded.", { many: w.many });
    default:
      return t("Clients could not be loaded.");
  }
}

/** The word for one. An own word with nothing for one reads "Client". */
export function oneTitle(w: WorkWord): string {
  switch (w.word) {
    // Its own key: four languages say "Customer" (a topic's kind) and "Client" with one word.
    case "customer":
      return t("workWord.customerOne");
    case "project":
      return t("Project");
    case "engagement":
      return t("Engagement");
    case "product":
      return t("Product");
    case "matter":
      return t("Matter");
    case "case":
      return t("Case");
    case "account":
      return t("Account");
    case "custom":
      return w.one || t("Client");
    default:
      return t("Client");
  }
}


/** What a topic of the customer kind is called: the chosen word when it is a name for a customer (Clients, Customers,
 *  Accounts), and "Customer" otherwise, as before there was a choice. */
export function customerKindLabel(w: WorkWord): string {
  return w.on && (w.word === "client" || w.word === "account") ? oneTitle(w) : t("Customer");
}

/** Words that Settings search also finds Topics by: the chosen word, as shown. */
export const searchWords = (w: WorkWord): string[] => (w.on ? [manyTitle(w), oneTitle(w)] : []);
