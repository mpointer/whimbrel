import { describe, expect, it } from "vitest";
import type { RoutingSettings } from "../generated/types";
import { hostedNotice } from "./aiModel";
import { leavesRows } from "./redesign/sections/memory/top/leavesModel";

const routing = { preferredProvider: "custom", customBaseUrl: "https://box.lan.example", customModel: "made-up-model", localOnly: true } as RoutingSettings;

describe("a custom server on the user's network", () => {
  it("is named as on the network in Local-only mode, never as on this PC", () => {
    expect(hostedNotice(routing, [], false, true)).toBe("Local-only mode is on: AI requests go to your custom server on your network.");
    expect(hostedNotice(routing, [], false, false)).toBe("Local-only mode is on: every AI request goes to Ollama on this PC.");
  });

  it("is listed as leaving this PC in Local-only mode", () => {
    const inputs = { hostedProviders: [], localOnly: true, customServer: true, customOnNetwork: true, syncOn: false, syncDevices: 0, googleAccounts: [], installCounts: false, typesafeKey: false, typesafeTopics: false, typesafeSteps: false, whimbrelAiTerms: null };
    const providers = leavesRows(inputs)[0]!;
    expect(providers.state).toBe("Local-only mode: AI requests go only to this PC and your server on your network.");
    expect(providers.active).toBe(true);
  });
});
