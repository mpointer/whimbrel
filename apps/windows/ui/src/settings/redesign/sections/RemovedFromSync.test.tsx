import { beforeEach, describe, expect, it, vi } from "vitest";
import { Tree, type TNode } from "../../../testkit/tree";

// A PC removed from sync (issue 1341), on the Sync & Devices section. The shell is faked at its one
// door, `invoke`, so what is checked is the Tauri commands and their arguments, which must be what the old cards send.
vi.mock("react", async (actual) => {
  const mod = (await import("../../../testkit/tree")).withStubbedHooks(await actual<typeof import("react")>());
  // useContext reads the context's default: the frame's JumpContext is null here, so nothing is "jumped to".
  const useContext = (c: { _currentValue: unknown }) => c._currentValue;
  return { ...mod, useContext, default: { ...(mod as unknown as { default: object }).default, useContext } };
});
vi.mock("../../../assets/mobile-beta-qr.svg", () => ({ default: "qr.svg" }));

type Answer = unknown | ((args: unknown) => unknown);
const h = vi.hoisted(() => ({ calls: [] as [string, unknown][], answers: {} as Record<string, unknown>, clip: [] as string[] }));
vi.mock("@tauri-apps/api/core", () => ({
  Channel: class {},
  invoke: async (cmd: string, args?: unknown) => {
    h.calls.push([cmd, args ?? null]);
    if (!(cmd in h.answers)) return null;
    const a = h.answers[cmd] as Answer;
    return typeof a === "function" ? (a as (x: unknown) => unknown)(args) : a;
  },
}));

const { DevicesSection } = await import("./DevicesSection");
const props = { onSection: () => {}, onRetentionSaved: () => {}, onOpenAutomations: () => {}, page: null, onPage: () => {} };

const ME = { id: "d-me", publicKey: "PUBKEY-ME-0000000", name: "Studio PC", status: "approved", thisDevice: true, platform: "windows", enrolledAtUnixMs: 1, comparisonCode: null };
const LAPTOP = { id: "d-lap", publicKey: "PUBKEY-LAP-000000", name: "Laptop", status: "approved", thisDevice: false, platform: "windows", enrolledAtUnixMs: 2, comparisonCode: null };
const NEW = { id: "d-new", publicKey: "PUBKEY-NEW-000000", name: "New tablet", status: "pending", thisDevice: false, platform: "windows", enrolledAtUnixMs: 3, comparisonCode: "4821" };
const READY = { state: "ready", message: null, deviceId: "k", deviceLimit: false, planUnknown: false, plan: { plan: "free", untilUnixMs: null, interval: null, billing: true, plusAvailable: false } };

beforeEach(() => {
  h.calls = [];
  h.clip = [];
  h.answers = {
    sync_status: READY,
    sync_refresh_plan: READY,
    sync_devices: [ME, LAPTOP, NEW],
    routines_cloud: { cloud_ui_enabled: false, runner_last_run_ms: null },
    client_pending_devices: { pending_devices: 0 },
    client_pending_device_ids: { devices: [] },
    calendar_accounts: { accessIssues: [], blocked: null, emails: ["a@example.test"], signInExpired: [], upcoming: 0 },
    gmail_accounts: { accounts: [{ email: "g@example.test", needsReconnect: false, sendOnly: false, signInExpired: false }], blocked: null },
    google_client_status: { clientId: null },
    google_removal_revokes: true,
    mcp_server_state: { enabled: true, status: "running", address: "127.0.0.1:4777", error: null },
    mcp_clients: [],
  };
  vi.stubGlobal("window", { addEventListener() {}, removeEventListener() {}, setInterval: () => 0, clearInterval() {}, dispatchEvent: () => true });
  vi.stubGlobal("setInterval", () => 0);
  vi.stubGlobal("clearInterval", () => {});
  vi.stubGlobal("document", { activeElement: null, getElementById: () => null });
  vi.stubGlobal("navigator", { clipboard: { writeText: (s: string) => void h.clip.push(s) } });
});

const settleAll = async (tree: Tree) => {
  for (let i = 0; i < 4; i++) await tree.settle();
  return tree;
};
const show = async (C: () => unknown) => settleAll(new Tree(C as () => unknown).render());
const commands = () => h.calls.map(([c]) => c);
const click = (b: TNode) => (b.props.onClick as () => void)();
/** The button with this exact accessible name, or this exact text when it has none. */
/** True when `needle` is anywhere the page could show it: a text, a value, an attribute. */

describe("a PC removed from sync", () => {
  const REMOVED = { ...READY, state: "error", removed: true, message: "This PC was removed from sync on another device." };
  const draw = async (view: object) => {
    h.answers.sync_status = view;
    h.answers.sync_refresh_plan = view;
    return show(() => <DevicesSection {...props} />);
  };

  it("asks to join again in place of Enable Sync", async () => {
    const tree = await draw(REMOVED);
    expect(tree.has("Removed")).toBe(true);
    expect(tree.has("Enable Sync (sign in with Google)")).toBe(false);
    click(tree.button("Ask to Join Again"));
    expect(commands()).toContain("sync_request_join_again");
    expect(commands()).not.toContain("sync_sign_in");
  });

  it("says why the last request did not go through", async () => {
    const tree = await draw({ ...REMOVED, joinError: "The sync server didn't take the request yet. Try again later." });
    expect(tree.has("The sync server didn't take the request yet. Try again later.")).toBe(true);
  });
});
