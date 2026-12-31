import { renderToStaticMarkup } from "react-dom/server";
import { beforeEach, expect, it, vi } from "vitest";
import { closedSections, FoldButton, toggleSection } from "./closedSections";

const kept = new Map<string, string>();
vi.stubGlobal("window", { localStorage: { getItem: (k: string) => kept.get(k) ?? null, setItem: (k: string, v: string) => void kept.set(k, v) } });
beforeEach(() => kept.clear());

it("keeps what is closed, and opens it again", () => {
  expect(closedSections()).toEqual([]);
  expect(toggleSection("recent", [])).toEqual(["recent"]);
  expect(toggleSection("clients.threads", ["recent"])).toEqual(["recent", "clients.threads"]);
  expect(closedSections()).toEqual(["recent", "clients.threads"]);
  expect(toggleSection("recent", ["recent", "clients.threads"])).toEqual(["clients.threads"]);
});

it("opens everything when what was kept can not be read", () => {
  kept.set("whimbrel.home.closedSections", "{not json");
  expect(closedSections()).toEqual([]);
  kept.set("whimbrel.home.closedSections", '{"a":1}');
  expect(closedSections()).toEqual([]);
});

it("closes and opens again when nothing can be kept", () => {
  const set = window.localStorage.setItem;
  window.localStorage.setItem = () => {
    throw new Error("full");
  };
  const closed = toggleSection("recent", []);
  expect(closed).toEqual(["recent"]);
  expect(toggleSection("recent", closed)).toEqual([]);
  window.localStorage.setItem = set;
});

it("shows the count only while closed", () => {
  const draw = (closed: boolean) => renderToStaticMarkup(<FoldButton words="Recent" closed={closed} count={3} onToggle={() => {}} />);
  expect(draw(true)).toContain('aria-expanded="false"');
  expect(draw(true)).toContain("<small>3</small>");
  expect(draw(false)).toContain('aria-expanded="true"');
  expect(draw(false)).not.toContain("<small>");
});
