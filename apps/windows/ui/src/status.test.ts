// The status colours (danger, warning, waiting, success): read from a palette, checked for contrast one
// at a time, and written as --status-* beside the 15 colours, which stay as the palette says.

import { describe, expect, it } from "vitest";
import { applySkin, paletteColors, statusColors, WHIMBREL } from "./skin";
import { DEFAULT_THEME, THEMES, contrastRatio, parseTheme, type Palette } from "./themes";
import tokensCss from "./tokens.css?raw";

const STATUSES = ["danger", "warning", "waiting", "success"] as const;

/** A person's own palette from before these tokens: its red is not Default's, and its amber and green
 *  are too faint on white. */
const OLD: Palette = {
  ...DEFAULT_THEME.light,
  backgroundPage: "#fafafa",
  backgroundCard: "#ffffff",
  textPrimary: "#111111",
  error: "#8a0f5c",
  warning: "#ffb300",
  success: "#66bb6a",
};
delete OLD.danger;
delete OLD.waiting;

describe("status colours", () => {
  it("are set by Default", () => {
    for (const mode of ["light", "dark"] as const) {
      expect(DEFAULT_THEME[mode].danger).toBe(DEFAULT_THEME[mode].error);
      expect(DEFAULT_THEME[mode].waiting).toMatch(/^#[0-9a-f]{6}$/);
    }
  });

  it("read on page and card in every bundled theme, with no fallback", () => {
    for (const theme of THEMES) {
      for (const mode of ["light", "dark"] as const) {
        const p = theme[mode];
        const colors = statusColors(p, mode);
        expect(colors["--status-danger"], `${theme.id} ${mode}`).toBe(p.danger);
        expect(colors["--status-waiting"], `${theme.id} ${mode}`).toBe(p.waiting);
        expect(colors["--status-warning"], `${theme.id} ${mode}`).toBe(p.warning);
        expect(colors["--status-success"], `${theme.id} ${mode}`).toBe(p.success);
        for (const status of STATUSES)
          for (const bg of [p.backgroundPage, p.backgroundCard])
            expect(contrastRatio(colors[`--status-${status}`], bg), `${theme.id} ${mode} ${status}`).toBeGreaterThanOrEqual(4.5);
      }
    }
  });

  it("leave a person's own colours alone and fall back one at a time", () => {
    const drawn = paletteColors({ id: "user-mine-p1", name: "Mine", author: "", light: OLD }, "light");
    expect(drawn["--color-warning"]).toBe("#ffb300");
    expect(drawn["--color-success"]).toBe("#66bb6a");
    expect(drawn["--color-error"]).toBe("#8a0f5c");
    expect(drawn["--status-danger"]).toBe("#8a0f5c");
    expect(drawn["--status-warning"]).toBe("#111111");
    expect(drawn["--status-success"]).toBe("#111111");
    expect(drawn["--status-waiting"]).toBe(DEFAULT_THEME.light.waiting);
  });

  it("ask 3 to 1 of a mark and 4.5 to 1 of words", () => {
    const colors = statusColors({ ...OLD, warning: "#808080" }, "light");
    expect(colors["--status-warning"]).toBe("#111111");
    expect(colors["--status-warning-mark"]).toBe("#808080");
  });

  it("take the dark waiting colour in the dark", () => {
    const dark: Palette = { ...DEFAULT_THEME.dark };
    delete dark.waiting;
    expect(statusColors(dark, "dark")["--status-waiting"]).toBe(DEFAULT_THEME.dark.waiting);
  });

  it("give a theme file without them its own red as danger, and keep the values it does set", () => {
    const own = parseTheme(JSON.stringify({ id: "mine", name: "Mine", light: { error: "#8A0F5C" } }), DEFAULT_THEME, () => {});
    expect(own?.light.danger).toBe("#8a0f5c");
    const set = parseTheme(JSON.stringify({ id: "mine", name: "Mine", light: { danger: "#8C0E08", waiting: "#123456" } }), DEFAULT_THEME, () => {});
    expect(set?.light.danger).toBe("#8c0e08");
    expect(set?.light.waiting).toBe("#123456");
    const bad = parseTheme(JSON.stringify({ id: "mine", name: "Mine", light: { danger: "red", error: "#8A0F5C" } }), DEFAULT_THEME, () => {});
    expect(bad?.light.danger).toBe("#8a0f5c");
  });

  it("are removed with the other colours when Default follows the system", () => {
    const props = new Map<string, string>();
    const root = {
      style: { setProperty: (n: string, v: string) => void props.set(n, v), removeProperty: (n: string) => props.delete(n), colorScheme: "" },
      setAttribute: () => {},
      removeAttribute: () => {},
    };
    applySkin(WHIMBREL, "slate", "light", root, false, false);
    expect(props.get("--status-waiting")).toBeDefined();
    applySkin(WHIMBREL, "default", "system", root, false, false);
    expect([...props.keys()].filter((n) => n.startsWith("--status-"))).toEqual([]);
  });

  it("are system colours under the High Contrast palette, which more contrast also draws", () => {
    const block = /:root\[data-palette="high-contrast"\]\s*\{([^}]*)\}/.exec(tokensCss)?.[1] ?? "";
    for (const status of STATUSES) {
      expect(block).toContain(`--status-${status}: CanvasText !important;`);
      expect(block).toContain(`--status-${status}-mark: CanvasText !important;`);
    }
    const attrs = new Map<string, string>();
    const root = {
      style: { setProperty: () => {}, removeProperty: () => true, colorScheme: "" },
      setAttribute: (n: string, v: string) => void attrs.set(n, v),
      removeAttribute: () => {},
    };
    applySkin(WHIMBREL, "slate", "light", root, false, true);
    expect(attrs.get("data-palette")).toBe("high-contrast");
  });

  it("have Default's values in tokens.css, and system colours under Windows contrast themes", () => {
    const dark = tokensCss.indexOf("@media (prefers-color-scheme: dark)");
    for (const [css, mode] of [[tokensCss.slice(0, dark), "light"], [tokensCss.slice(dark), "dark"]] as const)
      expect(css).toContain(`--status-waiting: ${DEFAULT_THEME[mode].waiting};`);
    for (const status of ["danger", "warning", "success"]) expect(tokensCss).toContain(`--status-${status}: var(--color-${status === "danger" ? "error" : status});`);
    for (const status of STATUSES) {
      expect(tokensCss).toContain(`--status-${status}: CanvasText !important;`);
      expect(tokensCss).toContain(`--status-${status}-mark: CanvasText !important;`);
    }
  });
});
