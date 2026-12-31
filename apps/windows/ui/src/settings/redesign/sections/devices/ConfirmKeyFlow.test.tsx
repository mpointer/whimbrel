import { beforeEach, describe, expect, it, vi } from "vitest";
import type { RecoveryProved } from "../../../../generated/types";
import { Tree, type } from "../../../../testkit/tree";
import { ConfirmKeyFlow } from "./ConfirmKeyFlow";
import { afterConfirm, provedProblem, recoveryCopy } from "./recoveryKeyModel";

vi.mock("react", async (actual) => (await import("../../../../testkit/tree")).withStubbedHooks(await actual<typeof import("react")>()));

const h = vi.hoisted(() => ({ calls: [] as { cmd: string; args: unknown }[], answer: { kind: "confirmed" } as unknown }));
vi.mock("@tauri-apps/api/event", () => ({ listen: () => Promise.resolve(() => {}) }));
vi.mock("@tauri-apps/api/core", () => ({
  invoke: async (cmd: string, args?: unknown) => {
    h.calls.push({ cmd, args });
    if (cmd === "backup_recovery_prove") return h.answer;
    if (cmd === "backup_recovery_choose_file") return { kind: "chosen", name: "my key.txt" };
    return null;
  },
}));

beforeEach(() => {
  h.calls = [];
  h.answer = { kind: "confirmed" };
});

const click = (n: { props: Record<string, unknown> }) => (n.props.onClick as () => void)();
const WORDS = Array.from({ length: 24 }, (_, i) => `word${i}`);
const proves = () => h.calls.filter((c) => c.cmd === "backup_recovery_prove").map((c) => c.args);

function open(replace: boolean) {
  const seen = { saved: 0, closed: 0 };
  const tree = new Tree(() => <ConfirmKeyFlow replace={replace} onClose={() => seen.closed++} onSaved={() => seen.saved++} onOpenLibraryKey={() => {}} />).render();
  return { tree, seen };
}

describe("Confirm key", () => {
  it("needs all 24 words, sends them once and finishes", async () => {
    const { tree, seen } = open(false);
    await tree.settle();
    type(tree.field("Recovery words"), WORDS.slice(0, 23).join(" "));
    await tree.settle();
    expect(tree.button("Confirm key").props.disabled).toBe(true);
    type(tree.field("Recovery words"), WORDS.join(" "));
    await tree.settle();
    click(tree.button("Confirm key"));
    await tree.settle();
    expect(proves()).toEqual([{ given: { kind: "words", words: WORDS }, replace: false }]);
    expect(seen).toEqual({ saved: 1, closed: 0 });
  });

  it("a wrong key keeps what was typed and does not finish", async () => {
    h.answer = { kind: "wrongKey" };
    const { tree, seen } = open(false);
    await tree.settle();
    type(tree.field("Recovery words"), WORDS.join(" "));
    await tree.settle();
    click(tree.button("Confirm key"));
    await tree.settle();
    expect(seen).toEqual({ saved: 0, closed: 0 });
    expect(tree.field("Recovery words").props.value).toBe(WORDS.join(" "));
  });

  it("the recovery file works too: only its passphrase is sent", async () => {
    const { tree, seen } = open(false);
    await tree.settle();
    click(tree.button("Open recovery file"));
    await tree.settle();
    type(tree.field("Passphrase for this file"), "a long enough passphrase");
    await tree.settle();
    click(tree.button("Confirm key"));
    await tree.settle();
    expect(proves()).toEqual([{ given: { kind: "file", passphrase: "a long enough passphrase" }, replace: false }]);
    expect(seen.saved).toBe(1);
  });
});

describe("Replace key", () => {
  it("proves the old key first and is not finished until the new one is saved", async () => {
    h.answer = { kind: "newWords", words: WORDS, minPassphraseChars: 12 };
    const { tree, seen } = open(true);
    await tree.settle();
    type(tree.field("Recovery words"), WORDS.join(" "));
    await tree.settle();
    click(tree.button("Continue"));
    await tree.settle();
    expect(proves()).toEqual([{ given: { kind: "words", words: WORDS }, replace: true }]);
    expect(seen).toEqual({ saved: 0, closed: 0 });
    expect(h.calls.some((c) => c.cmd === "backup_recovery_begin"), "the new words are already made").toBe(false);
    expect(tree.hasButton(recoveryCopy.copyWords())).toBe(true);
    expect(tree.hasButton(recoveryCopy.openLibraryKey()), "this PC's library key is not shown while replacing").toBe(false);
  });

  it("a lost answer says to keep both sets of words", () => {
    expect(afterConfirm({ kind: "unreachable" }, true).line?.text).toBe("Could not reach the server. Keep your old words and these new ones until this finishes.");
    expect(afterConfirm({ kind: "unreachable" }).line?.text).toBe("Could not reach the server.");
  });
});

describe("what a key that was not taken says", () => {
  it("one plain line for each", () => {
    const line = (p: RecoveryProved) => provedProblem(p, 0, "en");
    expect(line({ kind: "badWord", position: 5 })).toBe("Word 5 is not a valid word.");
    expect(line({ kind: "wrongKey" })).toBe("That is not the right key.");
    expect(line({ kind: "wrongPassphrase" })).toBe("This file won't open. Check the passphrase and try again.");
    expect(line({ kind: "unreachable" })).toBe("Could not reach the server.");
    expect(line({ kind: "notConfirmed" })).toBe("Your recovery key was not confirmed. Try again.");
    expect(line({ kind: "paused", retryAfterS: 600 })).toMatch(/^Too many tries\. This account is locked until .+\. Try again then\.$/);
    expect(line({ kind: "confirmed" })).toBeNull();
  });
});
