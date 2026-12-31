import { beforeEach, describe, expect, it, vi } from "vitest";
import {
  DEFAULT_SELECTION,
  FONT_MAP,
  HIGH_CONTRAST_PALETTE,
  MOTION_VARIABLES,
  MORE_CONTRAST_QUERY,
  THREAD,
  THREAD_MOVE_KEY,
  THREAD_SELECTION,
  WHIMBREL,
  LEGACY_THEME_KEY,
  PALETTE_KEY,
  REVISION_POLL_MS,
  SKIN_KEY,
  WEIGHTS,
  applySkin,
  borderVariables,
  chooseSkin,
  controlRadius,
  emphasisWeight,
  currentSelection,
  installedSkins,
  isCreamDefault,
  migrateThemeId,
  moveToThreadOnce,
  movedToThread,
  paletteColors,
  paletteToDraw,
  paletteMode,
  parseFace,
  surfaceRadius,
  readSelection,
  reloadSkins,
  resolveSelection,
  saveSelection,
  setInstalledSkins,
  skinAttributes,
  skinVariables,
  startSkin,
  type SkinDto,
  type SkinManifest,
  type SkinPalette,
} from "./skin";
import { APPEARANCE_KEY, cssVariable } from "./theme";
import { DEFAULT_THEME, THEMES, TOKENS, contrastFailures, parseTheme, themeById } from "./themes";
import { fakeWindow } from "./testWindow";

const tokensCss = (await import("./tokens.css?raw")).default;

/** The format's lists as the Mac's catalogue states them (hand-derived; core/skins pins it to the Rust). */
const catalogue = Object.values(
  import.meta.glob("../../../../core/skins/tests/fixtures/catalogue.json", { import: "default", eager: true }),
)[0] as { fonts: { families: string[]; weights: string[] } };

/** Every bundled skin, with the palettes it names: the plain themes and the ones in skins/palettes. */
const bundledManifests = Object.values(import.meta.glob("../../../../skins/*.json", { import: "default", eager: true }) as Record<string, SkinManifest>).filter(
  (m) => Array.isArray(m.palettes),
);
const palettePool: SkinPalette[] = [
  ...THEMES.map((t) => ({ id: t.id, name: t.name, author: t.author, light: t.light, dark: t.dark })),
  ...Object.values(import.meta.glob("../../../../skins/palettes/*.json", { import: "default", eager: true }) as Record<string, SkinPalette>),
];
const dtoFor = (skin: SkinManifest): SkinDto => ({
  skin,
  palettes: skin.palettes.flatMap((id) => palettePool.filter((p) => p.id === id)),
  builtIn: true,
});

const slate = themeById("slate");

/** A copy of Whimbrel's manifest with some of it replaced. */
function variant(patch: Partial<Omit<SkinManifest, "shape" | "typography">> & { shape?: Partial<SkinManifest["shape"]>; typography?: Partial<SkinManifest["typography"]> }): SkinDto {
  const base = WHIMBREL.skin;
  const skin: SkinManifest = {
    ...base,
    ...patch,
    shape: { ...base.shape, ...patch.shape },
    typography: { ...base.typography, ...patch.typography },
  };
  return { ...WHIMBREL, skin };
}

const colorProps = (props: Map<string, string>) => [...props.keys()].filter((k) => k.startsWith("--color-"));

beforeEach(() => {
  setInstalledSkins([]);
});

describe("fonts", () => {
  it("maps every allowed font family", () => {
    expect(catalogue.fonts.families).toHaveLength(9);
    for (const family of catalogue.fonts.families) {
      const stack = FONT_MAP[family];
      expect(stack, family).toBeTruthy();
      // Each ends in a generic family, so a missing font still draws in the right kind of face.
      expect(stack, family).toMatch(/(sans-serif|serif|monospace)$/);
    }
    expect(Object.keys(FONT_MAP).sort()).toEqual([...catalogue.fonts.families].sort());
  });

  it("maps every weight to a CSS weight, ascending", () => {
    expect(Object.keys(WEIGHTS).sort()).toEqual([...catalogue.fonts.weights].sort());
    const order = ["ultraLight", "thin", "light", "regular", "medium", "semibold", "bold", "heavy", "black"];
    expect(order.map((w) => WEIGHTS[w])).toEqual([100, 200, 300, 400, 500, 600, 700, 800, 900]);
  });

  it("reads family, weight and italic from a face name", () => {
    expect(parseFace("New York/semibold")).toEqual({ stack: FONT_MAP["New York"], weight: 600, italic: false });
    expect(parseFace("Avenir Next/ultraLight/italic")).toEqual({ stack: FONT_MAP["Avenir Next"], weight: 100, italic: true });
    expect(parseFace("SF Mono").weight).toBe(400);
  });

  it("draws a family or weight it does not know as Segoe regular rather than failing", () => {
    expect(parseFace("Comic Sans/blackest")).toEqual({ stack: FONT_MAP["SF Pro"], weight: 400, italic: false });
    expect(parseFace("")).toEqual({ stack: FONT_MAP["SF Pro"], weight: 400, italic: false });
  });
});

describe("applying a skin", () => {
  it("applies every variable for whimbrel", () => {
    const f = fakeWindow();
    applySkin(WHIMBREL, "default", "dark", f.root as unknown as HTMLElement, false);
    const set = (name: string) => f.props.get(name);
    expect(set("--font-display")).toBe(FONT_MAP["New York"]);
    expect(set("--font-body")).toBe(FONT_MAP["SF Pro"]);
    expect(set("--font-numerals")).toBe(FONT_MAP["SF Pro"]);
    expect(set("--font-label")).toBe(FONT_MAP["SF Pro"]);
    expect(set("--weight-display")).toBe("600");
    expect(set("--weight-body")).toBe("400");
    expect(set("--style-display")).toBe("normal");
    expect(set("--caps")).toBe("uppercase");
    expect(set("--caps-variant")).toBe("normal");
    expect(set("--radius")).toBe("12px");
    expect(set("--radius-control")).toBe("8px");
    expect(set("--border-style")).toBe("solid");
    expect(set("--border-width")).toBe("1px");
    expect(set("--density")).toBe("1");
    expect(set("--motion")).toBe("none");
    expect(f.attrs.get("data-skin")).toBe("whimbrel");
    expect(f.attrs.get("data-archetype")).toBe("standard");
    expect(f.attrs.get("data-header-band")).toBe("none");
    expect(f.attrs.get("data-dividers")).toBe("none");
    expect(f.attrs.get("data-texture")).toBe("none");
    expect(f.attrs.get("data-motion")).toBe("none");
    // And the 15 colours, from the dark variant of Default.
    expect(colorProps(f.props)).toHaveLength(15);
    expect(set("--color-background-page")).toBe(themeById("default").dark.backgroundPage);
    expect(f.attrs.get("data-theme")).toBe("dark");
    expect(f.root.style.colorScheme).toBe("dark");
  });

  it("sets the colours of the palette asked for, in the mode asked for", () => {
    const f = fakeWindow();
    applySkin(WHIMBREL, "slate", "light", f.root as unknown as HTMLElement, true);
    for (const token of TOKENS) expect(f.props.get(cssVariable(token)), token).toBe(slate.light[token]);
  });

  it("leaves Whimbrel's Default with System appearance to tokens.css, but still sets the skin variables", () => {
    const f = fakeWindow();
    applySkin(WHIMBREL, "slate", "dark", f.root as unknown as HTMLElement, false);
    applySkin(WHIMBREL, "default", "system", f.root as unknown as HTMLElement, true);
    expect(colorProps(f.props)).toHaveLength(0);
    expect(f.attrs.has("data-theme")).toBe(false);
    expect(f.root.style.colorScheme).toBe("");
    expect(f.props.get("--radius")).toBe("12px");
  });

  it("names the palette on the root (data-palette), so CSS can give Thread's palette its own control border; Default with System has none", () => {
    const f = fakeWindow();
    applySkin(WHIMBREL, "slate", "light", f.root as unknown as HTMLElement, false);
    expect(f.attrs.get("data-palette")).toBe("slate");
    applySkin(WHIMBREL, "default", "system", f.root as unknown as HTMLElement, true);
    expect(f.attrs.has("data-palette")).toBe(false);
  });

  it("draws the first palette when the one asked for is not offered", () => {
    const f = fakeWindow();
    applySkin(WHIMBREL, "no-such-palette", "light", f.root as unknown as HTMLElement, false);
    expect(f.props.get("--color-background-page")).toBe(themeById("default").light.backgroundPage);
  });

  it("follows the OS under System for any other palette, and an explicit appearance ignores it", () => {
    const f = fakeWindow();
    applySkin(WHIMBREL, "slate", "system", f.root as unknown as HTMLElement, true);
    expect(f.props.get("--color-background-page")).toBe(slate.dark.backgroundPage);
    expect(f.root.style.colorScheme).toBe("");
    applySkin(WHIMBREL, "slate", "light", f.root as unknown as HTMLElement, true);
    expect(f.props.get("--color-background-page")).toBe(slate.light.backgroundPage);
    expect(f.root.style.colorScheme).toBe("light");
  });

  it("derives shape, density, caps and motion from the skin", () => {
    const vars = skinVariables(
      variant({ shape: { radius: 15, border: "dashed", borderWidth: 2.5, density: "airy" }, typography: { caps: "small" }, motion: "subtle" }).skin,
    );
    expect(vars["--radius"]).toBe("15px");
    expect(vars["--radius-control"]).toBe("10px");
    expect(vars["--border-style"]).toBe("dashed");
    expect(vars["--border-width"]).toBe("2.5px");
    expect(vars["--density"]).toBe("1.25");
    expect(vars["--caps"]).toBe("none");
    expect(vars["--caps-variant"]).toBe("small-caps");
    expect(vars["--motion"]).toBe("subtle");
    expect(skinVariables(variant({ shape: { density: "compact" } }).skin)["--density"]).toBe("0.75");
    expect(skinVariables(variant({ typography: { caps: "none" } }).skin)["--caps"]).toBe("none");
    expect(skinVariables(variant({ typography: { caps: "none" } }).skin)["--caps-variant"]).toBe("normal");
  });

  it("rounds the control radius like core/skins: two thirds of the radius", () => {
    expect([0, 1, 2, 3, 4, 12, 15, 24].map(controlRadius)).toEqual([0, 1, 1, 2, 3, 8, 10, 16]);
  });

  it("sets the surface radius to one and a half times the radius, as on the Mac", () => {
    const surface = (radius: number) => skinVariables(variant({ shape: { radius } }).skin)["--radius-surface"];
    expect([0, 2, 8, 12, 15, 24].map(surface)).toEqual(["0px", "3px", "12px", "18px", "22.5px", "36px"]);
    expect(skinVariables(WHIMBREL.skin)["--radius-surface"]).toBe("18px");
    expect(surfaceRadius(variant({ shape: { radius: 12 } }).skin)).toBe(18);
  });

  it("keeps Thread's surface radius at the 16px it has always drawn", () => {
    expect(THREAD.skin.shape.radius).toBe(8);
    expect(skinVariables(THREAD.skin)["--radius-surface"]).toBe("16px");
    expect(skinVariables(THREAD.skin)["--radius"]).toBe("8px");
    expect(skinVariables(THREAD.skin)["--border-style"]).toBe("solid");
    expect(skinVariables(THREAD.skin)["--border-width"]).toBe("1px");
    expect(skinVariables(THREAD.skin)["--border-trim"]).toBe("0px");
  });

  it("draws a double border with three times the line width and gives the padding back the two extra lines", () => {
    expect(borderVariables("double", 1)).toEqual({ "--border-style": "double", "--border-width": "3px", "--border-trim": "2px" });
    expect(borderVariables("double", 1.5)).toEqual({ "--border-style": "double", "--border-width": "4.5px", "--border-trim": "3px" });
    expect(borderVariables("double", 2)).toEqual({ "--border-style": "double", "--border-width": "6px", "--border-trim": "4px" });
  });

  it("caps a double border at 6px in all: line, gap and line are each at most 2px", () => {
    for (const width of [3, 4]) {
      expect(borderVariables("double", width)).toEqual({ "--border-style": "double", "--border-width": "6px", "--border-trim": "4px" });
    }
    // the box keeps its size at every width: border plus the trimmed padding equals the capped border plus the padding
    for (const width of [1, 1.5, 2, 3, 4]) {
      const v = borderVariables("double", width);
      expect(parseFloat(v["--border-width"]) + 16 - parseFloat(v["--border-trim"])).toBe(Math.min(width, 2) + 16);
      expect(parseFloat(v["--border-width"])).toBeLessThanOrEqual(6);
    }
  });

  it("draws a line under one pixel solid, and leaves every other border as it was", () => {
    expect(borderVariables("double", 0.5)).toEqual({ "--border-style": "solid", "--border-width": "0.5px", "--border-trim": "0px" });
    expect(borderVariables("solid", 2)).toEqual({ "--border-style": "solid", "--border-width": "2px", "--border-trim": "0px" });
    expect(borderVariables("dashed", 2.5)).toEqual({ "--border-style": "dashed", "--border-width": "2.5px", "--border-trim": "0px" });
    expect(borderVariables("none", 0)).toEqual({ "--border-style": "none", "--border-width": "0px", "--border-trim": "0px" });
  });

  it("sets the double border from an Almanac-shaped skin", () => {
    const vars = skinVariables(variant({ shape: { radius: 2, border: "double", borderWidth: 1, density: "airy" } }).skin);
    expect([vars["--radius"], vars["--radius-control"], vars["--radius-surface"]]).toEqual(["2px", "1px", "3px"]);
    expect([vars["--border-style"], vars["--border-width"], vars["--border-trim"]]).toEqual(["double", "3px", "2px"]);
    expect(vars["--density"]).toBe("1.25");
  });

  it("carries weight and italic into their own variables", () => {
    const vars = skinVariables(variant({ typography: { label: "Georgia/black/italic" } }).skin);
    expect(vars["--font-label"]).toBe(FONT_MAP["Georgia"]);
    expect(vars["--weight-label"]).toBe("900");
    expect(vars["--style-label"]).toBe("italic");
  });

  it("sets body emphasis two steps over the body weight, never past 800 and never under the body", () => {
    const emphasis = (body: string) => skinVariables(variant({ typography: { body } }).skin)["--weight-emphasis"];
    expect(emphasis("SF Pro/regular")).toBe("600");
    expect(emphasis("SF Pro/ultraLight")).toBe("300");
    expect(emphasis("SF Pro/medium")).toBe("700");
    expect(emphasis("SF Pro/semibold")).toBe("800");
    expect(emphasis("SF Pro/heavy")).toBe("800");
    expect(emphasis("SF Pro/black")).toBe("900");
    expect(emphasisWeight(400)).toBe(600);
  });

  it("sets Thread's type variables to what Thread has always drawn", () => {
    const vars = skinVariables(THREAD.skin);
    expect(["display", "body", "numerals", "label"].map((r) => vars[`--weight-${r}`])).toEqual(["600", "400", "600", "400"]);
    expect(["display", "body", "numerals", "label"].map((r) => vars[`--style-${r}`])).toEqual(["normal", "normal", "normal", "normal"]);
    expect(vars["--weight-emphasis"]).toBe("600");
    expect(vars["--caps"]).toBe("none");
    expect(vars["--caps-variant"]).toBe("normal");
  });

  it("maps caps upper and small to their own properties", () => {
    const caps = (c: string) => skinVariables(variant({ typography: { caps: c as never } }).skin);
    expect([caps("upper")["--caps"], caps("upper")["--caps-variant"]]).toEqual(["uppercase", "normal"]);
    expect([caps("small")["--caps"], caps("small")["--caps-variant"]]).toEqual(["none", "small-caps"]);
  });

  it("names the skin's layout, band, dividers and texture", () => {
    const attrs = skinAttributes({
      ...WHIMBREL.skin,
      id: "x",
      today: { archetype: "glass", options: {} },
      decoration: { headerBand: "stripes-diagonal", dividers: "chalk", texture: "grain", imagery: [] },
    });
    expect(attrs).toEqual({ "data-skin": "x", "data-archetype": "glass", "data-header-band": "stripes-diagonal", "data-dividers": "chalk", "data-texture": "grain", "data-motion": "none" });
  });

  it("applies every bundled skin in both modes without a gap", () => {
    expect(bundledManifests.map((m) => m.id).sort()).toEqual(["almanac", "game-day", "high-contrast", "hypermodern", "reference", "retro-terminal", "thread", "whimbrel"]);
    for (const manifest of bundledManifests) {
      const dto = dtoFor(manifest);
      expect(dto.palettes.length, manifest.id).toBeGreaterThan(0);
      for (const palette of dto.palettes) {
        for (const appearance of ["light", "dark"] as const) {
          const f = fakeWindow();
          applySkin(dto, palette.id, appearance, f.root as unknown as HTMLElement, false);
          for (const [name, value] of f.props) expect(value, `${manifest.id} ${name}`).not.toBe("");
          expect(f.props.has("--font-display"), manifest.id).toBe(true);
          expect(f.attrs.get("data-archetype"), manifest.id).toBe(manifest.today.archetype);
        }
      }
    }
  });
});

describe("the Thread skin, bundled as data behind the hidden redesign flag", () => {
  const thread = bundledManifests.find((m) => m.id === "thread")!;
  const paletteText = (
    Object.values(import.meta.glob("../../../../skins/palettes/thread.json", { query: "?raw", import: "default", eager: true })) as string[]
  )[0];

  it("is a skin in the existing format, on the Standard layout, in the system face", () => {
    expect(thread.name).toBe("Thread");
    expect(thread.palettes).toEqual(["thread"]);
    expect(thread.today).toEqual({ archetype: "standard", options: { nextMeeting: "card", timeline: "line", labels: "plain", ask: "field", actions: "buttons" } });
    expect(thread.motion).toBe("subtle");
    expect(thread.shape).toEqual({ radius: 8, border: "solid", borderWidth: 1, density: "regular" });
    expect(thread.typography.caps).toBe("none");
    for (const face of [thread.typography.display, thread.typography.body, thread.typography.numerals, thread.typography.label]) expect(face.split("/")[0]).toBe("SF Pro");
    expect(Object.keys(thread).sort()).toEqual(Object.keys(WHIMBREL.skin).sort());
  });

  it("keeps Whimbrel's icons and every language's strings", () => {
    const whimbrel = bundledManifests.find((m) => m.id === "whimbrel")!;
    expect(thread.icons).toEqual(whimbrel.icons);
    expect(thread.voice).toEqual(whimbrel.voice);
    expect(thread.voiceLocalized).toEqual(whimbrel.voiceLocalized);
  });

  it("has a palette that the theme parser takes with zero repairs, light and dark", () => {
    const reports: string[] = [];
    const theme = parseTheme(paletteText, DEFAULT_THEME, (m) => reports.push(m));
    expect(reports).toEqual([]);
    expect(theme?.id).toBe("thread");
    const file = JSON.parse(paletteText) as { light: Record<string, string>; dark: Record<string, string> };
    expect(theme?.light).toEqual(Object.fromEntries(Object.entries(file.light).map(([k, v]) => [k, v.toLowerCase()])));
    expect(theme?.dark).toEqual(Object.fromEntries(Object.entries(file.dark).map(([k, v]) => [k, v.toLowerCase()])));
  });
});

describe("palettes that ship one variant", () => {
  const dark: SkinPalette = { id: "night", name: "Night", author: "", dark: slate.dark };
  const light: SkinPalette = { id: "day", name: "Day", author: "", light: slate.light };

  it("force the appearance they have", () => {
    expect(paletteMode(dark, "light", false)).toBe("dark");
    expect(paletteMode(dark, "system", false)).toBe("dark");
    expect(paletteMode(light, "dark", true)).toBe("light");
    expect(paletteMode({ ...dark, light: slate.light }, "light", true)).toBe("light");
    expect(paletteMode({ ...dark, light: slate.light }, "system", true)).toBe("dark");
  });

  it("draw all 15 colours from the variant that exists", () => {
    expect(Object.keys(paletteColors(dark, "light")).filter((name) => name.startsWith("--color-"))).toHaveLength(15);
    expect(paletteColors(dark, "light")["--color-text-primary"]).toBe(slate.dark.textPrimary);
    expect(paletteColors(light, "dark")["--color-text-primary"]).toBe(slate.light.textPrimary);
  });

  it("set the browser's color-scheme to the forced mode even under System", () => {
    const f = fakeWindow();
    applySkin({ ...WHIMBREL, palettes: [dark] }, "night", "system", f.root as unknown as HTMLElement, false);
    expect(f.attrs.get("data-theme")).toBe("dark");
    expect(f.root.style.colorScheme).toBe("dark");
  });
});

describe("migrating a plain theme", () => {
  it("migrates each old theme id", () => {
    expect(migrateThemeId("default")).toEqual({ skinId: "whimbrel", paletteId: "default" });
    expect(migrateThemeId("slate")).toEqual({ skinId: "whimbrel", paletteId: "slate" });
    expect(migrateThemeId("sepia")).toEqual({ skinId: "whimbrel", paletteId: "sepia" });
    expect(migrateThemeId("high-contrast")).toEqual({ skinId: "high-contrast", paletteId: "high-contrast" });
  });

  it("sends an id it does not know to Whimbrel's Default", () => {
    expect(migrateThemeId("someone-elses")).toEqual({ skinId: "whimbrel", paletteId: "default" });
    expect(migrateThemeId("")).toEqual({ skinId: "whimbrel", paletteId: "default" });
  });
});

describe("remembering the choice", () => {
  it("starts on Whimbrel, Default and System when nothing is stored", () => {
    expect(readSelection(fakeWindow().win)).toEqual(DEFAULT_SELECTION);
    expect(DEFAULT_SELECTION).toEqual({ skinId: "whimbrel", paletteId: "default", appearance: "system" });
  });

  it("round-trips a choice under skinId, paletteId and appearance, the keys the plan names", () => {
    const { win, data } = fakeWindow();
    saveSelection({ skinId: "game-day", paletteId: "purple-gold", appearance: "dark" }, win);
    expect(data).toEqual({ skinId: "game-day", paletteId: "purple-gold", appearance: "dark" });
    expect(readSelection(win)).toEqual({ skinId: "game-day", paletteId: "purple-gold", appearance: "dark" });
    expect([SKIN_KEY, PALETTE_KEY, APPEARANCE_KEY]).toEqual(["skinId", "paletteId", "appearance"]);
  });

  it("carries an old themeId over on first launch, and leaves it stored for a downgrade", () => {
    const { win, data } = fakeWindow({ stored: { themeId: "high-contrast", appearance: "dark" } });
    expect(readSelection(win)).toEqual({ skinId: "high-contrast", paletteId: "high-contrast", appearance: "dark" });
    expect(data).toEqual({ themeId: "high-contrast", appearance: "dark", skinId: "high-contrast", paletteId: "high-contrast" });
    expect(LEGACY_THEME_KEY).toBe("themeId");
  });

  it("does not read themeId once a skin is stored", () => {
    const { win } = fakeWindow({ stored: { themeId: "sepia", skinId: "whimbrel", paletteId: "slate" } });
    expect(readSelection(win).paletteId).toBe("slate");
  });

  it("uses Default when a skin is stored without a palette", () => {
    expect(readSelection(fakeWindow({ stored: { skinId: "almanac" } }).win)).toEqual({ skinId: "almanac", paletteId: "default", appearance: "system" });
  });

  it("treats an unknown appearance as System and keeps an unknown skin id as stored", () => {
    const { win } = fakeWindow({ stored: { skinId: "no-longer-installed", paletteId: "x", appearance: "sepia" } });
    expect(readSelection(win)).toEqual({ skinId: "no-longer-installed", paletteId: "x", appearance: "system" });
  });

  it("copes with storage that throws, on both read and write", () => {
    const { win } = fakeWindow({ storageThrows: true });
    // Nothing can be remembered, so the move to Thread cannot be recorded: the session shows Thread, the new default.
    expect(readSelection(win)).toEqual(THREAD_SELECTION);
    expect(() => saveSelection({ skinId: "almanac", paletteId: "paper", appearance: "dark" }, win)).not.toThrow();
  });
});

describe("which skin a choice shows", () => {
  const retro = dtoFor(bundledManifests.find((m) => m.id === "retro-terminal")!);
  const list = [WHIMBREL, retro];

  it("unknown stored skin falls back to whimbrel", () => {
    const { dto, palette } = resolveSelection(list, { skinId: "gone", paletteId: "default", appearance: "system" });
    expect(dto.skin.id).toBe("whimbrel");
    expect(palette.id).toBe("default");
  });

  it("shows the skin's first palette when the stored one is not offered", () => {
    const { dto, palette } = resolveSelection(list, { skinId: "retro-terminal", paletteId: "slate", appearance: "system" });
    expect(dto.skin.id).toBe("retro-terminal");
    expect(palette.id).toBe(retro.palettes[0].id);
  });

  it("shows exactly what was stored when it is installed", () => {
    const { dto, palette } = resolveSelection(list, { skinId: "whimbrel", paletteId: "sepia", appearance: "dark" });
    expect([dto.skin.id, palette.id]).toEqual(["whimbrel", "sepia"]);
  });

  it("always has Whimbrel first, whatever the shell returned", () => {
    setInstalledSkins([retro]);
    expect(installedSkins().map((s) => s.skin.id)).toEqual(["whimbrel", "retro-terminal"]);
    setInstalledSkins([retro, { ...WHIMBREL, builtIn: false }]);
    expect(installedSkins().map((s) => s.skin.id)).toEqual(["whimbrel", "retro-terminal"]);
    expect(installedSkins()[0].builtIn).toBe(false);
  });
});

describe("Whimbrel before the shell answers", () => {
  it("is the bundled manifest with the three plain themes it names", () => {
    expect(WHIMBREL.skin.id).toBe("whimbrel");
    expect(WHIMBREL.palettes.map((p) => p.id)).toEqual(["default", "slate", "sepia"]);
    expect(WHIMBREL.builtIn).toBe(true);
  });

  it("is what tokens.css already says, so the first paint needs no script", () => {
    const declared = (name: string): string | undefined => {
      const m = new RegExp(`${name}:\\s*([^;]+);`).exec(tokensCss);
      const value = m?.[1].trim();
      const alias = value && /^var\((--[a-z-]+)\)$/.exec(value);
      return alias ? declared(alias[1]) : value;
    };
    // --radius-surface is the one exception: the stylesheet holds Thread's 16px so Thread paints right from the start, and
    // Classic gets its 18px from skin.ts.
    for (const [name, value] of Object.entries(skinVariables(WHIMBREL.skin))) {
      // The motion variables are left out of the stylesheet on purpose: unset is how Thread keeps the motion it has.
      if (MOTION_VARIABLES.includes(name)) expect(declared(name), name).toBeUndefined();
      else if (name !== "--radius-surface") expect(declared(name), name).toBe(value);
    }
    expect(declared("--radius-surface")).toBe(skinVariables(THREAD.skin)["--radius-surface"]);
    expect(skinVariables(WHIMBREL.skin)["--radius-surface"]).toBe("18px");
  });
});

describe("the page follows the choice", () => {
  const fixture = (id: string): SkinDto => dtoFor(bundledManifests.find((m) => m.id === id)!);

  it("paints Classic's own look at once, with nothing from the shell, for someone the move was already looked at for", () => {
    const f = fakeWindow({ systemDark: true, stored: { [THREAD_MOVE_KEY]: "1" } });
    startSkin(f.win, () => new Promise(() => {}));
    expect(colorProps(f.props)).toHaveLength(0); // Default and System: tokens.css alone
    expect(f.props.get("--radius")).toBe("12px");
    expect(f.attrs.get("data-archetype")).toBe("standard");
  });

  it("applies a stored plain theme before the shell answers", () => {
    const f = fakeWindow({ stored: { themeId: "slate", appearance: "dark" } });
    startSkin(f.win, () => new Promise(() => {}));
    expect(f.props.get("--color-background-page")).toBe(slate.dark.backgroundPage);
    expect(f.attrs.get("data-theme")).toBe("dark");
  });

  it("switches to the stored skin once the shell answers", async () => {
    const f = fakeWindow({ stored: { skinId: "retro-terminal", paletteId: fixture("retro-terminal").palettes[0].id, appearance: "light" } });
    const load = vi.fn(async () => [WHIMBREL, fixture("retro-terminal")]);
    startSkin(f.win, load);
    expect(f.attrs.get("data-skin")).toBe("whimbrel"); // not known yet: Whimbrel's look
    await vi.waitFor(() => expect(f.attrs.get("data-skin")).toBe("retro-terminal"));
    expect(f.attrs.get("data-archetype")).toBe("terminal");
    expect(f.props.get("--font-body")).toBe(FONT_MAP["SF Mono"]);
    expect(load).toHaveBeenCalledTimes(1);
  });

  it("keeps Whimbrel, without throwing, when the shell fails", async () => {
    const warn = vi.spyOn(console, "warn").mockImplementation(() => {});
    const f = fakeWindow({ stored: { skinId: "retro-terminal" } });
    startSkin(f.win, async () => {
      throw new Error("shell unavailable");
    });
    await vi.waitFor(() => expect(warn).toHaveBeenCalled());
    expect(f.attrs.get("data-skin")).toBe("whimbrel");
    warn.mockRestore();
  });

  it("follows the OS live under System, and stops following once the explicit choice is made", () => {
    const f = fakeWindow({ stored: { skinId: "whimbrel", paletteId: "slate", appearance: "system" } });
    startSkin(f.win, () => new Promise(() => {}));
    expect(f.props.get("--color-background-page")).toBe(slate.light.backgroundPage);
    f.flipSystem(true);
    expect(f.props.get("--color-background-page")).toBe(slate.dark.backgroundPage);
    chooseSkin({ skinId: "whimbrel", paletteId: "slate", appearance: "light" }, f.win);
    f.flipSystem(false);
    f.flipSystem(true);
    expect(f.props.get("--color-background-page")).toBe(slate.light.backgroundPage);
  });

  it("repaints when another window changes the choice, and ignores unrelated storage", () => {
    const f = fakeWindow({ stored: { [THREAD_MOVE_KEY]: "1" } });
    startSkin(f.win, () => new Promise(() => {}));
    f.data[SKIN_KEY] = "whimbrel";
    f.data[PALETTE_KEY] = "sepia";
    f.data[APPEARANCE_KEY] = "dark";
    f.storageEvent("unrelated");
    expect(colorProps(f.props)).toHaveLength(0);
    f.storageEvent(PALETTE_KEY);
    expect(f.props.get("--color-background-page")).toBe(themeById("sepia").dark.backgroundPage);
    f.data[APPEARANCE_KEY] = "light";
    f.storageEvent(null); // storage.clear() reports a null key
    expect(f.props.get("--color-background-page")).toBe(themeById("sepia").light.backgroundPage);
  });

  it("stops listening, and ignores a late answer, when asked to", async () => {
    const f = fakeWindow({ stored: { skinId: "retro-terminal" } });
    let answer: (list: SkinDto[]) => void = () => {};
    const stop = startSkin(f.win, () => new Promise((resolve) => (answer = resolve)));
    expect(f.listeners()).toBe(2);
    stop();
    expect(f.listeners()).toBe(0);
    answer([WHIMBREL, fixture("retro-terminal")]);
    await Promise.resolve();
    expect(f.attrs.get("data-skin")).toBe("whimbrel");
  });

  it("remembers a pick and shows it", () => {
    const f = fakeWindow();
    startSkin(f.win, () => new Promise(() => {}));
    chooseSkin({ skinId: "whimbrel", paletteId: "sepia", appearance: "dark" }, f.win);
    expect(f.data).toMatchObject({ skinId: "whimbrel", paletteId: "sepia", appearance: "dark" });
    expect(f.props.get("--color-background-page")).toBe(themeById("sepia").dark.backgroundPage);
    expect(currentSelection()).toEqual({ skinId: "whimbrel", paletteId: "sepia", appearance: "dark" });
  });

  it("still applies a pick for this session when storage is blocked, and an OS change does not undo it", () => {
    const f = fakeWindow({ storageThrows: true });
    startSkin(f.win, () => new Promise(() => {}));
    chooseSkin({ skinId: "whimbrel", paletteId: "slate", appearance: "system" }, f.win);
    f.flipSystem(true);
    expect(f.props.get("--color-background-page")).toBe(slate.dark.backgroundPage);
  });

  it("clears every colour when the user goes back to Whimbrel's Default with System", () => {
    const f = fakeWindow();
    startSkin(f.win, () => new Promise(() => {}));
    chooseSkin({ skinId: "whimbrel", paletteId: "slate", appearance: "dark" }, f.win);
    expect(colorProps(f.props)).toHaveLength(15);
    chooseSkin(DEFAULT_SELECTION, f.win);
    expect(colorProps(f.props)).toHaveLength(0);
    expect(f.attrs.has("data-theme")).toBe(false);
    expect(f.root.style.colorScheme).toBe("");
  });

  it("remote_delete_of_selected_falls_back: to Whimbrel, kept, when the shown skin is gone on reload", async () => {
    const f = fakeWindow({ stored: { skinId: "retro-terminal" } });
    startSkin(f.win, async () => [WHIMBREL, fixture("retro-terminal")]);
    await vi.waitFor(() => expect(f.attrs.get("data-skin")).toBe("retro-terminal"));
    await reloadSkins(f.win, async () => [WHIMBREL]);
    expect(f.attrs.get("data-skin")).toBe("whimbrel");
    // As the Mac does: the choice itself moves to Whimbrel (its Default), keeping the appearance.
    expect(f.data[SKIN_KEY]).toBe("whimbrel");
    expect(currentSelection().skinId).toBe("whimbrel");
  });

  it("reloads the skins when the shell's revision moves (a change synced from another device)", async () => {
    vi.useFakeTimers();
    try {
      const f = fakeWindow();
      let revision = 0;
      const load = vi.fn(async () => [WHIMBREL]);
      const stop = startSkin(f.win, load, async () => revision);
      await vi.advanceTimersByTimeAsync(REVISION_POLL_MS * 2);
      expect(load).toHaveBeenCalledTimes(1); // nothing synced yet
      revision = 8;
      await vi.advanceTimersByTimeAsync(REVISION_POLL_MS);
      expect(load).toHaveBeenCalledTimes(2);
      // A change synced before a window's first look still reloads it.
      const late = fakeWindow();
      const lateLoad = vi.fn(async () => [WHIMBREL]);
      const stopLate = startSkin(late.win, lateLoad, async () => 3);
      await vi.advanceTimersByTimeAsync(REVISION_POLL_MS);
      expect(lateLoad).toHaveBeenCalledTimes(2);
      stopLate();
      stop();
      revision = 9;
      await vi.advanceTimersByTimeAsync(REVISION_POLL_MS * 2);
      expect(load).toHaveBeenCalledTimes(2); // stopped: no more polling
    } finally {
      vi.useRealTimers();
    }
  });

  it("knows every bundled plain theme through Whimbrel and High Contrast", () => {
    for (const theme of THEMES) {
      const { skinId, paletteId } = migrateThemeId(theme.id);
      const f = fakeWindow({ stored: { skinId, paletteId, appearance: "light", [THREAD_MOVE_KEY]: "1" } });
      setInstalledSkins([fixture("high-contrast")]);
      startSkin(f.win, () => new Promise(() => {}));
      expect(f.props.get("--color-text-primary"), theme.id).toBe(theme.light.textPrimary);
    }
  });
});

describe("the move to Thread, once per device", () => {
  const sel = (skinId: string, paletteId: string, appearance: "system" | "light" | "dark" = "system") => ({ skinId, paletteId, appearance });

  it("moves the cream default, keeping the appearance, and nothing else", () => {
    expect(movedToThread(sel("whimbrel", "default"), false)).toEqual(sel("thread", "thread"));
    expect(movedToThread(sel("whimbrel", "default", "dark"), false)).toEqual(sel("thread", "thread", "dark"));
    for (const keep of [sel("whimbrel", "slate"), sel("whimbrel", "sepia"), sel("high-contrast", "high-contrast"), sel("almanac", "parchment"), sel("retro-terminal", "phosphor"), sel("thread", "thread"), sel("user-mine-1", "default"), sel("whimbrel", "someone-elses")]) {
      expect(movedToThread(keep, false), `${keep.skinId}/${keep.paletteId}`).toBe(keep);
    }
  });

  it("never moves anyone once it has been looked at on the device", () => {
    const cream = sel("whimbrel", "default");
    expect(movedToThread(cream, true)).toBe(cream);
    expect(isCreamDefault(cream)).toBe(true);
    expect(isCreamDefault(sel("whimbrel", "slate"))).toBe(false);
  });

  it("moves a device with nothing stored, and leaves the marker", () => {
    const f = fakeWindow({ stored: { appearance: "dark" } });
    moveToThreadOnce(f.win);
    expect(f.data).toMatchObject({ skinId: "thread", paletteId: "thread", appearance: "dark", [THREAD_MOVE_KEY]: "1" });
  });

  it("moves a stored Classic with the Default palette", () => {
    const f = fakeWindow({ stored: { skinId: "whimbrel", paletteId: "default", appearance: "light" } });
    moveToThreadOnce(f.win);
    expect(readSelection(f.win)).toEqual(sel("thread", "thread", "light"));
  });

  it("keeps Slate, Sepia and every other skin, and still leaves the marker", () => {
    for (const stored of [{ skinId: "whimbrel", paletteId: "slate" }, { skinId: "whimbrel", paletteId: "sepia" }, { skinId: "retro-terminal", paletteId: "phosphor" }, { skinId: "high-contrast", paletteId: "high-contrast" }]) {
      const f = fakeWindow({ stored });
      moveToThreadOnce(f.win);
      expect(f.data).toMatchObject({ ...stored, [THREAD_MOVE_KEY]: "1" });
    }
  });

  it("carries an old plain theme over first: Default moves, Slate stays, High Contrast stays High Contrast", () => {
    const run = (themeId: string) => {
      const f = fakeWindow({ stored: { themeId } });
      moveToThreadOnce(f.win);
      return readSelection(f.win);
    };
    expect(run("default")).toEqual(sel("thread", "thread"));
    expect(run("slate")).toEqual(sel("whimbrel", "slate"));
    expect(run("high-contrast")).toEqual(sel("high-contrast", "high-contrast"));
  });

  it("does not move a person who picks Classic afterwards, on the next launch or in another window", () => {
    const f = fakeWindow();
    startSkin(f.win, () => new Promise(() => {}));
    expect(currentSelection()).toEqual(sel("thread", "thread"));
    chooseSkin(DEFAULT_SELECTION, f.win);
    startSkin(f.win, () => new Promise(() => {})); // the next launch, or another window
    expect(currentSelection()).toEqual(DEFAULT_SELECTION);
    expect(f.data).toMatchObject({ skinId: "whimbrel", paletteId: "default" });
  });

  it("is safe when several windows start at once: they decide from the same storage and agree", () => {
    const f = fakeWindow({ stored: { skinId: "whimbrel", paletteId: "default" } });
    const windows = [f.win, f.win, f.win];
    windows.forEach((w) => moveToThreadOnce(w));
    expect(readSelection(f.win)).toEqual(sel("thread", "thread"));
    // A window that starts between the two writes still ends in the same place.
    const g = fakeWindow({ stored: { skinId: "thread", paletteId: "thread" } });
    moveToThreadOnce(g.win);
    expect(readSelection(g.win)).toEqual(sel("thread", "thread"));
    expect(g.data[THREAD_MOVE_KEY]).toBe("1");
  });

  it("writes the choice before the marker, so a window that sees the marker never reads cream", () => {
    const order: string[] = [];
    const f = fakeWindow({ stored: { skinId: "whimbrel", paletteId: "default" } });
    const store = f.win.localStorage;
    const setItem = store.setItem.bind(store);
    store.setItem = (key: string, value: string) => {
      order.push(key);
      setItem(key, value);
    };
    moveToThreadOnce(f.win);
    expect(order.indexOf(SKIN_KEY)).toBeGreaterThanOrEqual(0);
    expect(order.indexOf(SKIN_KEY)).toBeLessThan(order.indexOf(THREAD_MOVE_KEY));
  });

  it("copes with storage that throws or is missing", () => {
    expect(() => moveToThreadOnce(fakeWindow({ storageThrows: true }).win)).not.toThrow();
  });

  it("is already done by the first paint: a fresh window paints Thread's colors with nothing from the shell", () => {
    const f = fakeWindow();
    startSkin(f.win, () => new Promise(() => {}));
    expect(f.attrs.get("data-skin")).toBe("thread");
    expect(f.attrs.get("data-palette")).toBe("thread");
    expect(f.props.get("--color-background-page")).toBe(THREAD.palettes[0].light!.backgroundPage);
  });

  it("is not undone by a skin list that lacks Thread: the choice, the marker and the paint stay", async () => {
    const f = fakeWindow();
    startSkin(f.win, async () => [WHIMBREL]);
    await Promise.resolve();
    await reloadSkins(f.win, async () => [WHIMBREL]);
    expect(f.data).toMatchObject({ skinId: "thread", paletteId: "thread", [THREAD_MOVE_KEY]: "1" });
    expect(currentSelection().skinId).toBe("thread");
    expect(f.attrs.get("data-skin")).toBe("thread");
  });

  it("takes the shell's own Thread entry once it answers", async () => {
    const f = fakeWindow();
    const shells = { ...THREAD, skin: { ...THREAD.skin, name: "Thread (from the shell)" } };
    startSkin(f.win, async () => [WHIMBREL, shells]);
    await vi.waitFor(() => expect(installedSkins().find((s) => s.skin.id === "thread")?.skin.name).toBe("Thread (from the shell)"));
  });
});

describe("high contrast follows the system", () => {
  const fixture = (id: string): SkinDto => dtoFor(bundledManifests.find((m) => m.id === id)!);
  const hc = HIGH_CONTRAST_PALETTE!;

  it("has a palette, readable in light and in dark", () => {
    expect(hc.id).toBe("high-contrast");
    expect(contrastFailures(hc.light!)).toEqual([]);
    expect(contrastFailures(hc.dark!)).toEqual([]);
  });

  it("picks the palette to draw: the picked one normally, High Contrast whatever the pick while more contrast is asked for", () => {
    for (const dto of [WHIMBREL, THREAD, fixture("retro-terminal"), fixture("game-day")]) {
      for (const palette of dto.palettes) {
        expect(paletteToDraw(palette, false)).toBe(palette);
        expect(paletteToDraw(palette, true)).toBe(hc);
      }
    }
  });

  it("asks for more contrast only when the system does and Windows contrast themes are not in charge", () => {
    expect(MORE_CONTRAST_QUERY).toBe("(prefers-contrast: more) and (not (forced-colors: active))");
  });

  it("draws every bundled skin's own shape and fonts in the High Contrast colors, in light and dark", () => {
    for (const manifest of bundledManifests) {
      const dto = dtoFor(manifest);
      for (const mode of ["light", "dark"] as const) {
        const f = fakeWindow();
        applySkin(dto, dto.palettes[0].id, mode, f.root as unknown as HTMLElement, mode === "dark", true);
        for (const token of TOKENS) expect(f.props.get(`--color-${token.replace(/[A-Z]/g, (c) => `-${c.toLowerCase()}`)}`), `${manifest.id} ${mode} ${token}`).toBe(hc[mode]![token]);
        expect(f.attrs.get("data-palette")).toBe("high-contrast");
        expect(f.attrs.get("data-theme")).toBe(mode);
        expect(f.attrs.get("data-skin")).toBe(manifest.id);
        expect(f.props.get("--radius")).toBe(`${manifest.shape.radius}px`);
      }
    }
  });

  it("covers the cream default too, which is otherwise left to tokens.css", () => {
    const f = fakeWindow();
    applySkin(WHIMBREL, "default", "system", f.root as unknown as HTMLElement, true, true);
    expect(colorProps(f.props)).toHaveLength(15);
    expect(f.props.get("--color-background-page")).toBe(hc.dark!.backgroundPage);
  });

  it("starts in high contrast, follows the setting live both ways, and never changes what is stored", () => {
    const f = fakeWindow({ stored: { skinId: "retro-terminal", paletteId: "phosphor", appearance: "dark", [THREAD_MOVE_KEY]: "1" }, contrastMore: true });
    setInstalledSkins([WHIMBREL, fixture("retro-terminal")]);
    const before = { ...f.data };
    startSkin(f.win, () => new Promise(() => {}));
    expect(f.props.get("--color-background-page")).toBe(hc.dark!.backgroundPage);
    expect(f.attrs.get("data-skin")).toBe("retro-terminal");
    f.flipContrast(false);
    expect(f.props.get("--color-background-page")).toBe(fixture("retro-terminal").palettes[0].dark!.backgroundPage);
    expect(f.attrs.get("data-palette")).toBe("phosphor");
    f.flipContrast(true);
    expect(f.props.get("--color-background-page")).toBe(hc.dark!.backgroundPage);
    expect(f.data).toEqual(before);
  });

  it("shows components the palette that is drawn, and stops listening when asked to", () => {
    const f = fakeWindow({ stored: { skinId: "whimbrel", paletteId: "slate", [THREAD_MOVE_KEY]: "1" }, contrastMore: true });
    const stop = startSkin(f.win, () => new Promise(() => {}));
    expect(resolveSelection(installedSkins(), currentSelection(), true).palette).toBe(hc);
    expect(resolveSelection(installedSkins(), currentSelection()).palette.id).toBe("slate");
    stop();
    expect(f.listeners()).toBe(0);
  });
});
