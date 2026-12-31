import { describe, expect, it } from "vitest";
import { answeringLocallyLine, newTurn, statusLine } from "./chat/chatModel";
import { destinationText } from "./hotkeyPanel/hotkeyPanelModel";
import { answeredLine, askLabel, resolveSend } from "./library/redesign/findModel";
import type { RoutePreviewView } from "./generated/types";
import { placeOf } from "./onNetwork";

const preview = (provider: string): RoutePreviewView => ({ destination: "local", local: true, mayFallBack: false, provider, reason: "ok", requireLocal: true });
const turn = (provider: string | null) => ({ answeredLocally: true, routedLocally: false, excludedClient: false, saved: false, provider });

describe("which computer answers", () => {
  it("names the network only for the person's own server there, and claims nothing when it can't know", () => {
    expect(placeOf("custom_local", true)).toBe("network");
    expect(placeOf("custom_local", false)).toBe("pc");
    expect(placeOf("custom_local", null)).toBe("unknown");
    expect(placeOf("ollama", true)).toBe("pc");
    expect(placeOf(null, true)).toBe("unknown");
    expect(placeOf(null, false)).toBe("pc");
  });

  it("words the Ask button", () => {
    expect(askLabel(preview("custom_local"), true)).toBe("Ask, on your server");
    expect(askLabel(preview("custom_local"), false)).toBe("Ask, on this PC");
    expect(askLabel(preview("custom_local"), null)).toBe("Ask locally");
    expect(askLabel(preview("ollama"), true)).toBe("Ask, on this PC");
  });

  it("words the line under an answer, and keeps a saved one neutral", () => {
    expect(answeredLine(turn("custom_local"), true)).toBe("Answered by your server on your network.");
    expect(answeredLine(turn("custom_local"), false)).toBe("Answered on this PC.");
    expect(answeredLine({ ...turn("custom_local"), saved: true }, true)).toBe("Answered by a local model.");
  });

  it("words the waiting line for an excluded client", () => {
    const waiting = { ...newTurn("q"), status: "blocking" as const, routedLocally: true, provider: "custom_local" };
    expect(statusLine(waiting, true)).toBe("Answering on your server on your network: this question involves a client excluded from hosted models…");
    expect(statusLine(waiting, false)).toBe(answeringLocallyLine("pc"));
    expect(statusLine({ ...waiting, provider: null }, true)).toBe(answeringLocallyLine("unknown"));
  });

  it("words the hotkey panel's line", () => {
    expect(destinationText({ kind: "local" }, true)).toBe("This will be answered by your server on your network");
    expect(destinationText({ kind: "local_only" }, true)).toBe("This will be answered by your server on your network only");
    expect(destinationText({ kind: "local" }, false)).toBe("This will be answered on this computer");
    expect(destinationText({ kind: "hosted", provider: "anthropic" }, true)).toBe("The text above will be sent to Anthropic");
  });
});

describe("a promise of this PC", () => {
  const press = (shownOnNetwork: boolean | null, fresh: string, now: () => Promise<boolean>) =>
    resolveSend(preview("ollama"), async () => preview(fresh), undefined, undefined, { shownOnNetwork, readNow: now });

  it("does not send when the answer would now come from the server on the network", async () => {
    expect(await press(false, "custom_local", async () => true)).toEqual({ go: false, why: "route" });
    expect(await press(false, "custom_local", () => Promise.reject(new Error("no")))).toEqual({ go: false, why: "route" });
  });

  it("sends when it still comes from this PC, or the button already named the server", async () => {
    expect((await press(false, "custom_local", async () => false)).go).toBe(true);
    expect((await press(false, "ollama", async () => true)).go).toBe(true);
    const named = await resolveSend(preview("custom_local"), async () => preview("custom_local"), undefined, undefined, { shownOnNetwork: true, readNow: async () => true });
    expect(named.go).toBe(true);
  });
});

describe("a promise of this PC the route can't confirm", () => {
  const server = (now: boolean) => ({ shownOnNetwork: false, readNow: async () => now });
  const refused: RoutePreviewView = { ...preview("ollama"), destination: "refused", local: false, provider: null, reason: "local_only_no_local_model" };

  it("holds when the route can't be read and the server is now on the network", async () => {
    const unreadable = () => Promise.reject(new Error("no"));
    expect(await resolveSend(preview("ollama"), unreadable, undefined, undefined, server(true))).toEqual({ go: false, why: "route" });
    expect((await resolveSend(preview("ollama"), unreadable, undefined, undefined, server(false))).go).toBe(true);
  });

  it("holds after a refused preview too", async () => {
    expect(await resolveSend(refused, async () => preview("custom_local"), undefined, undefined, server(true))).toEqual({ go: false, why: "route" });
    expect((await resolveSend(refused, async () => refused, undefined, undefined, server(true))).go).toBe(true);
  });
});
