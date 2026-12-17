// The redesigned Settings tab (docs/ui-redesign/screens/settings.md), drawn only with the hidden redesign switch on.
// The frame: a search field and the section list on the left (a labelled picker in a narrow window or at large text),
// the open section on the right, the whole group centred with a maximum width as Today and Find are. The sections
// are in ./sections; each reads and writes through the same api.ts commands as the old cards.
import { useEffect, useRef, useState } from "react";
import { profileSuggestions } from "../../api";
import { t } from "../../l10n";
import { isSettingsBackKey, settingsPageRowId, WSettingsBackLink, WSettingsLayout, WSettingsNav, WSettingsSearchResults, type WSettingsNavItem } from "../../system";
import { SETTINGS_SEARCH_ENTRIES, type SettingsSearchEntry } from "../settingsSearch";
import type { SettingsSectionId } from "../settingsSections";
import { JumpContext } from "./jump";
import { pageFor, pageTitle, sectionPages } from "./pages";
import { jumpNotice, jumpStep, type JumpNotice } from "./jumpNotice";
import { REDESIGN_SECTIONS, redesignSectionTitle, sectionPickerLabel } from "./sections";
import { REDESIGN_SEARCH_ENTRIES, searchRedesign, searchTitle } from "./search";
import { ConnectorsSection } from "./sections/ConnectorsSection";
import { McpTokenHost } from "./sections/connectors/McpTokenHost";
import { DevicesSection } from "./sections/DevicesSection";
import { AiSection } from "./sections/AiSection";
import { GeneralSection } from "./sections/GeneralSection";
import { MeetingsSection } from "./sections/MeetingsSection";
import { MemorySection } from "./sections/MemorySection";
import { PlanSection } from "./sections/PlanSection";
import { ProfileSection } from "./sections/ProfileSection";
import { StatusSection } from "./sections/StatusSection";
import { TopicsSection } from "./sections/TopicsSection";
import type { SectionProps } from "./types";
import "./settings-redesign.css";

/** How often the Profile badge recounts the suggestions waiting for Add or Dismiss (as the old tab does). */
const BADGE_REFRESH_MS = 30_000;
/** How long the mark stays on a row a search result opened. */
const JUMP_MS = 2500;
/** How long to wait for a card to load before giving up on finding the row. */
const FIND_MS = 3000;
/** What the person does that ends the wait for a late card: after it, focus and scroll are theirs. */
const USER_MOVES = ["wheel", "touchmove", "keydown", "pointerdown"] as const;
/** How long the "not shown" hint stays under the search field. */
const NOTICE_MS = 6000;

export function SectionBody({ section, ...props }: SectionProps & { section: SettingsSectionId }) {
  switch (section) {
    case "status":
      return <StatusSection {...props} />;
    case "general":
      return <GeneralSection {...props} />;
    case "profile":
      return <ProfileSection {...props} />;
    case "plan":
      return <PlanSection {...props} />;
    case "capture":
      return <MemorySection {...props} />;
    case "meetings":
      return <MeetingsSection {...props} />;
    case "ai":
      return <AiSection {...props} />;
    case "topics":
      return <TopicsSection {...props} />;
    case "devices":
      return <DevicesSection {...props} />;
    case "connectors":
      return <ConnectorsSection {...props} />;
  }
}

/** The ids the search can open, so a jump to something the registry does not know is ignored. */
const KNOWN_ANCHORS = new Set(SETTINGS_SEARCH_ENTRIES.map((e) => e.id));

/** Keeps `data-settings-anchor` equal to the element's id wherever that id is a search anchor, and nowhere else: a node
 *  React reuses for another row (after a state change) loses the stamp it carried for the row it used to be. Idempotent. */
export function stampAnchors(root: ParentNode): void {
  for (const el of root.querySelectorAll<HTMLElement>("[data-settings-anchor]")) {
    const id = el.getAttribute("id");
    const want = id !== null && KNOWN_ANCHORS.has(id) ? id : null;
    if (want === null) el.removeAttribute("data-settings-anchor");
    else if (el.getAttribute("data-settings-anchor") !== want) el.setAttribute("data-settings-anchor", want);
  }
  for (const id of KNOWN_ANCHORS) {
    const el = root.querySelector<HTMLElement>(`[id="${id}"]`);
    if (el && el.getAttribute("data-settings-anchor") !== id) el.setAttribute("data-settings-anchor", id);
  }
}

export function RedesignedSettings(props: {
  section: SettingsSectionId;
  onSection: (id: SettingsSectionId) => void;
  onRetentionSaved: () => void;
  onOpenAutomations: () => void;
  /** A setting a button elsewhere asked for (a search registry id), with a new seq for each ask. */
  anchor?: { id: string; seq: number } | null;
}) {
  const { section, onSection, onRetentionSaved, onOpenAutomations, anchor } = props;
  const [pending, setPending] = useState(0);
  const [query, setQuery] = useState("");
  const [jump, setJump] = useState<string | null>(null);
  const [notice, setNotice] = useState<JumpNotice | null>(null);
  const heading = useRef<HTMLHeadingElement>(null);
  const first = useRef(true);
  // The open page and the section it belongs to (issue 1338). A page of another section is not open here.
  const [pageState, setPageState] = useState<{ section: SettingsSectionId; id: string } | null>(null);
  const page = pageState && pageState.section === section && sectionPages(section).some((p) => p.id === pageState.id) ? pageState.id : null;
  const openTitle = pageTitle(section, page);
  // The page Back left, so focus goes back to its row in the list.
  const leftPage = useRef<string | null>(null);
  // Ends the wait for a late card (below). A search jump ends it too: the jump brings its own row into view.
  const stopWait = useRef<(() => void) | null>(null);
  const setPage = (id: string | null) => {
    if (id === null) leftPage.current = page;
    setPageState(id === null ? null : { section, id });
  };
  const results = searchRedesign(query);
  const searching = query.trim() !== "";

  useEffect(() => {
    const count = () => profileSuggestions().then((list) => setPending(list.length), () => {});
    count();
    const timer = setInterval(count, BADGE_REFRESH_MS);
    return () => clearInterval(timer);
  }, [section]);

  // A section opened from elsewhere (the nav, a hand-off from another tab) starts on its first page.
  useEffect(() => {
    if (pageState && pageState.section !== section) setPageState(null);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [section]);

  // Choosing a section or a page moves focus to its heading, so a screen reader starts there, and an opened page starts
  // at its top. Back puts focus on the row of the page it left. Not on the first draw, and not when a search result is
  // about to move focus to its own row.
  useEffect(() => {
    if (first.current) {
      first.current = false;
      return;
    }
    const left = leftPage.current;
    leftPage.current = null;
    if (jump) return;
    const backRow = () => (left ? document.getElementById(settingsPageRowId(left))?.querySelector<HTMLElement>("button") : null) ?? null;
    const toRow = (row: HTMLElement) => {
      row.focus({ preventScroll: true });
      row.scrollIntoView?.({ block: "nearest" });
    };
    if (left && page === null) {
      const row = backRow();
      if (row) {
        toRow(row);
        return;
      }
    }
    // Arrowing the picker (a select in a narrow window) must not pull focus away from it.
    if (document.activeElement?.tagName !== "SELECT") heading.current?.focus({ preventScroll: true });
    // An opened page starts at its top: the Back link, above the title, below the sticky bar (its scroll-margin). Scrolling
    // the title itself to the top hid Back on a page long enough to scroll that far (the AI pages).
    const toTop = () => (content.current?.querySelector<HTMLElement>(".w-sback") ?? heading.current)?.scrollIntoView?.({ block: "start" });
    if (page !== null) toTop();
    // Some cards draw after this runs, once their command answers (Backups: its row on the first page, its card on its
    // page). For a short while, watch them come in: Back moves focus from the heading to the row once the row is drawn,
    // and an opened page that was too short to scroll to its top goes there once it is long enough. Only while focus is
    // still on the heading, and until the person scrolls, types or clicks (issue 1338).
    const root = content.current;
    if (!root || (page === null && !left) || typeof MutationObserver === "undefined") return;
    const watch = new MutationObserver(() => {
      // Only while focus is still where this put it: on the heading.
      if (document.activeElement !== heading.current) return stop();
      if (page === null) {
        const row = backRow();
        if (!row) return;
        toRow(row);
        stop();
      } else toTop();
    });
    const stop = () => {
      if (stopWait.current === stop) stopWait.current = null;
      watch.disconnect();
      clearTimeout(timer);
      for (const type of USER_MOVES) window.removeEventListener(type, stop, true);
    };
    const timer = setTimeout(stop, FIND_MS);
    for (const type of USER_MOVES) window.addEventListener(type, stop, true);
    watch.observe(root, { childList: true, subtree: true });
    stopWait.current = stop;
    return stop;
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [section, page]);

  // Alt+Left goes back from an open page, as in File Explorer.
  useEffect(() => {
    if (page === null) return;
    const onKey = (ev: KeyboardEvent) => {
      if (!isSettingsBackKey(ev)) return;
      // Not while a dialog is open (Delete everything, a new MCP token): the key belongs to it.
      if (document.querySelector('dialog[open], [aria-modal="true"]')) return;
      ev.preventDefault();
      // Leave the field first, as a click on Back does, so a half-typed value is saved the same way.
      (document.activeElement as HTMLElement | null)?.blur?.();
      setPage(null);
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [page, section]);

  // A search result: open its section, then bring the row (or the card) into view. Cards load first, so look again
  // each frame until it is there. A row marks itself through `useJump`; a card gets focus on its heading. The mark is
  // kept for JUMP_MS from the moment the row first exists, not from the click, so a slow card does not lose it.
  useEffect(() => {
    if (!jump) return;
    stopWait.current?.();
    const started = Date.now();
    let frame = 0;
    let timer: ReturnType<typeof setTimeout> | undefined;
    let hinted = false;
    let moved = false;
    const acted = () => {
      moved = true;
      // After the hint, acting ends the late watch, so a row that draws now takes no focus (issue 1355).
      if (!hinted) return;
      setNotice(null);
      setJump(null);
    };
    for (const type of USER_MOVES) window.addEventListener(type, acted, true);
    const target = REDESIGN_SEARCH_ENTRIES.find((e) => e.id === jump);
    const title = target ? searchTitle(target) : "";
    const look = () => {
      const el = document.getElementById(jump);
      const step = jumpStep(!!el, Date.now() - started, moved, FIND_MS, NOTICE_MS);
      if (step === "open" && el) {
        setNotice(jumpNotice(true, title));
        if (el.classList.contains("w-scard")) {
          const h = el.querySelector<HTMLElement>("h2, h3, h4");
          h?.setAttribute("tabindex", "-1");
          h?.focus({ preventScroll: true });
          el.scrollIntoView?.({ block: "start" });
        }
        timer = setTimeout(() => setJump(null), JUMP_MS);
        return;
      }
      if (step === "stop") {
        setJump(null);
        return;
      }
      if (step === "hint" && !hinted) {
        // The section is open but this row is not drawn in this state (a Free plan has no Manage, a signed-out Mac no
        // device name), or its card is still loading: say so, and keep looking for a while.
        hinted = true;
        setNotice(jumpNotice(false, title));
      }
      frame = requestAnimationFrame(look);
    };
    frame = requestAnimationFrame(look);
    return () => {
      cancelAnimationFrame(frame);
      if (timer) clearTimeout(timer);
      for (const type of USER_MOVES) window.removeEventListener(type, acted, true);
    };
  }, [jump]);

  // The hint goes away by itself, and as soon as the person types, picks a section or searches again.
  useEffect(() => {
    if (!notice) return;
    const timer = setTimeout(() => setNotice(null), NOTICE_MS);
    return () => clearTimeout(timer);
  }, [notice]);

  // The parts take an `id` for a jump; the reorganisation's tests and search read `data-settings-anchor`. The frame writes
  // that attribute on every element whose id is a registry anchor, now and as cards load, so a row carries the same
  // value in both tabs.
  const content = useRef<HTMLDivElement>(null);
  useEffect(() => {
    const root = content.current;
    if (!root) return;
    const stamp = () => stampAnchors(root);
    stamp();
    const watch = new MutationObserver(stamp);
    watch.observe(root, { childList: true, subtree: true });
    return () => watch.disconnect();
  }, [section]);

  // Open a section, and with an anchor the page that draws that setting, then bring it into view (issue 1338).
  const goTo = (id: SettingsSectionId, to?: string) => {
    onSection(id);
    const target = to ? pageFor(id, to) : null;
    setPageState(target ? { section: id, id: target } : null);
    setJump(null);
    setNotice(null);
    // A new value even for the same row, so a second search for it marks it again.
    if (to && KNOWN_ANCHORS.has(to)) setTimeout(() => setJump(to), 0);
  };

  // A button in another tab asked for a setting (App passes it with the section).
  useEffect(() => {
    if (anchor) goTo(section, anchor.id);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [anchor?.seq]);

  const open = (id: string) => {
    const entry: SettingsSearchEntry | undefined = results.find((r) => r.id === id);
    if (!entry || !KNOWN_ANCHORS.has(id)) return;
    setQuery("");
    goTo(entry.section, id);
  };

  const items: WSettingsNavItem[] = REDESIGN_SECTIONS.map((id) => ({
    id,
    label: redesignSectionTitle(id),
    ...(id === "profile" && pending > 0 ? { badge: pending, badgeLabel: t("{n} suggestions waiting", { n: String(pending) }) } : {}),
  }));

  const nav = (
    <>
      <input
        type="search"
        className="w-input rs-search"
        placeholder={t("Search settings")}
        aria-label={t("Search settings")}
        value={query}
        onChange={(ev) => {
          setQuery(ev.target.value);
          setNotice(null);
        }}
        onKeyDown={(ev) => {
          if (ev.key === "Enter" && results[0]) open(results[0].id);
          if (ev.key === "Escape") setQuery("");
        }}
      />
      {notice?.kind === "hidden" && (
        <p className="rs-notice" role="status">
          {notice.hint}
        </p>
      )}
      {notice?.kind === "shown" && (
        <p className="rs-sr-only" role="status">
          {notice.announce}
        </p>
      )}
      {searching ? (
        <WSettingsSearchResults
          results={results.map((r) => ({ id: r.id, title: searchTitle(r), section: redesignSectionTitle(r.section) }))}
          onOpen={open}
          summary={t("{n} settings found", { n: String(results.length) })}
          label={t("Search settings")}
        />
      ) : (
        <WSettingsNav
          label={t("Settings")}
          selectLabel={sectionPickerLabel()}
          items={items}
          selected={section}
          onSelect={(id) => {
            // Choosing a section in the list, even the one shown, opens its first page.
            setPageState(null);
            onSection(id as SettingsSectionId);
          }}
        />
      )}
    </>
  );

  return (
    <div className="rs-frame">
      <WSettingsLayout nav={nav}>
        <div className="rs-content" data-settings-section={section} ref={content}>
          {openTitle !== null && <WSettingsBackLink sectionTitle={redesignSectionTitle(section)} onBack={() => setPage(null)} />}
          <h2 className="rs-title" tabIndex={-1} ref={heading} id={`settings-${section}-title`}>
            {openTitle ?? redesignSectionTitle(section)}
          </h2>
          {/* Above the section switch: a new MCP token's dialog (and the notice after a token nobody copied) must outlive a change of section. */}
          <McpTokenHost />
          <JumpContext.Provider value={jump}>
            <SectionBody section={section} onSection={goTo} onRetentionSaved={onRetentionSaved} onOpenAutomations={onOpenAutomations} page={page} onPage={setPage} />
          </JumpContext.Provider>
        </div>
      </WSettingsLayout>
    </div>
  );
}
