import { describe, expect, it } from "vitest";
import { leavesRows, providerState, type LeavesInputs } from "./leavesModel";
import { BANNED_PHRASES } from "./memoryTopModel";

const quiet: LeavesInputs = {
  hostedProviders: [],
  localOnly: false,
  syncOn: false,
  syncDevices: 0,
  googleAccounts: [],
  installCounts: false,
  typesafeKey: false,
  typesafeTopics: false,
  typesafeSteps: false,
};
const row = (i: LeavesInputs, id: string) => leavesRows(i).find((r) => r.id === id)!;

describe("What leaves this PC", () => {
  it("has the Mac's five channels, in its order", () => {
    expect(leavesRows(quiet).map((r) => r.id)).toEqual(["providers", "syncRelay", "updateCheck", "google", "typesafe"]);
  });

  it("names providers with keys, and Whimbrel AI in its own sentence", () => {
    expect(providerState(["Anthropic", "OpenAI"])).toBe("Keys for Anthropic, OpenAI.");
    expect(providerState(["Whimbrel AI"])).toBe("Whimbrel AI (prepaid credit).");
    expect(providerState(["Google", "Whimbrel AI"])).toBe("Keys for Google. Whimbrel AI (prepaid credit).");
    const r = row({ ...quiet, hostedProviders: ["Anthropic"] }, "providers");
    expect(r.active).toBe(true);
    expect(r.sees).toContain("The text of the window you ask about is sent to the model you chose");
  });

  it("says no AI request leaves this PC in Local-only mode, and that only local models run without keys", () => {
    const local = row({ ...quiet, hostedProviders: ["Anthropic"], localOnly: true }, "providers");
    expect(local.state).toBe("Local-only mode: no AI requests leave this PC.");
    expect(local.active).toBe(false);
    expect(local.sees).not.toContain("window you ask about");
    expect(row(quiet, "providers").state).toBe("No hosted keys. Only local models run.");
  });

  it("adds Whimbrel AI's data terms when it is used", () => {
    expect(row({ ...quiet, hostedProviders: ["Whimbrel AI"], whimbrelAiTerms: "Terms here." }, "providers").sees).toMatch(/Terms here\.$/);
  });

  it("gives sync's state and device count", () => {
    expect(row(quiet, "syncRelay").state).toBe("Off.");
    const on = row({ ...quiet, syncOn: true, syncDevices: 2 }, "syncRelay");
    expect(on.state).toBe("On, 2 device(s).");
    expect(on.active).toBe(true);
  });

  it("says what the update check carries, with the install-count facts only while that switch is on", () => {
    expect(row(quiet, "updateCheck").state).toBe("Always on. It carries nothing about you.");
    expect(row(quiet, "updateCheck").sees).not.toContain("which week you installed");
    const counted = row({ ...quiet, installCounts: true }, "updateCheck");
    expect(counted.state).toBe("Always on.");
    expect(counted.sees).toContain("which week you installed Whimbrel");
  });

  it("lists connected Google accounts", () => {
    expect(row(quiet, "google").state).toBe("No account connected.");
    const two = row({ ...quiet, googleAccounts: ["a@north-wind.test", "b@x.com"] }, "google");
    expect(two.state).toBe("a@north-wind.test, b@x.com");
    expect(two.items).toEqual(["a@north-wind.test", "b@x.com"]);
    expect(row(quiet, "google").items).toBeUndefined();
  });

  it("says what TypeSafe does on Windows, never the Mac's reply ranking or the title check", () => {
    const sees = row(quiet, "typesafe").sees;
    expect(sees).toContain("sort them into topics and find steps");
    expect(sees).not.toMatch(/reply|title/i);
    expect(row(quiet, "typesafe").state).toBe("Off (the default).");
    const key = { ...quiet, typesafeKey: true };
    expect(row(key, "typesafe").state).toBe("Key saved. Topics and steps are off.");
    expect(row(key, "typesafe").active).toBe(false);
    expect(row({ ...key, typesafeTopics: true }, "typesafe").state).toBe("On: topics.");
    expect(row({ ...key, typesafeSteps: true }, "typesafe").state).toBe("On: steps.");
    const both = row({ ...key, typesafeTopics: true, typesafeSteps: true }, "typesafe");
    expect(both.state).toBe("On: topics and steps.");
    expect(both.active).toBe(true);
    const local = row({ ...key, typesafeTopics: true, localOnly: true }, "typesafe");
    expect(local.state).toBe("Local-only mode is on, so nothing is sent to TypeSafe.");
    expect(local.active).toBe(false);
  });

  it("never claims nothing leaves, and says this PC, not this Mac", () => {
    const all = leavesRows({ ...quiet, hostedProviders: ["Anthropic"], syncOn: true, installCounts: true, typesafeKey: true, typesafeTopics: true })
      .flatMap((r) => [r.title, r.when, r.sees, r.state])
      .join(" ");
    expect(all).not.toMatch(/nothing leaves|never leaves|we never receive/i);
    expect(all).not.toContain("this Mac");
    expect(all).not.toMatch(/[–—]/);
    for (const banned of BANNED_PHRASES) expect(all).not.toContain(banned);
  });
});
