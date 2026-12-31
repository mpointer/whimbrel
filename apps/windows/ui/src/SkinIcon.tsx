import { useSkin } from "./useSkin";
import { ICON_FONT, ICON_TABLE, iconGlyph, type IconRole } from "./skinIcons";
import { SkinImage } from "./today/skinImage";
import type { TabId } from "./tabs";

/** The role each sidebar tab draws (the Mac's shell: Library is the Ask screen). */
/** Each tab's skin role. Topics has none (the Mac draws a fixed "tag"), so skins don't change it. */
export const TAB_ICON: Record<TabId, IconRole | null> = {
  today: "today",
  meetings: "meetings",
  notes: null,
  library: "ask",
  topics: null,
  conversations: null,
  automations: "routines",
  integrations: null,
  settings: "settings",
};

/** A tab's icon: its skin role's, or a fixed glyph (Topics a tag, Conversations bubbles, Integrations a link, Notes a page). */
export function TabIcon({ id }: { id: TabId }) {
  const role = TAB_ICON[id];
  if (role) return <SkinIcon role={role} />;
  const symbol = id === "conversations" ? "bubble.left.and.bubble.right" : id === "integrations" ? "link" : id === "notes" ? "doc.text" : "tag";
  const tag = ICON_TABLE.find((e) => e.symbol === symbol);
  return (
    <span className="skin-icon" style={{ fontFamily: ICON_FONT }} aria-hidden="true">
      {tag ? String.fromCodePoint(tag.fluent) : ""}
    </span>
  );
}

/** A role's icon in the skin: one glyph from Segoe Fluent Icons (Segoe MDL2 Assets as the fallback). */
export function SkinIcon({ role }: { role: IconRole }) {
  const { skin } = useSkin();
  return (
    <span className="skin-icon" style={{ fontFamily: ICON_FONT }} aria-hidden="true">
      {iconGlyph(skin, role)}
    </span>
  );
}

/** The skin's header band above every top-level screen, and its header image on Home only (`image`): a working screen (a note, a
 *  list, a chat) gets the window back, so it has the band (at most 12 px) and no image, never more than 56 px in all. The Memory
 *  control, the recording state, the recording notice and the exclusion settings are not skin decoration and are not touched here.
 *  A skin with neither (Whimbrel, High Contrast) adds nothing. */
export function SkinHeader({ image = false }: { image?: boolean }) {
  const { skin, imagery } = useSkin();
  return (
    <div className="skin-header">
      {image ? <SkinImage imagery={imagery} skinId={skin.id} placement="header" /> : null}
      <div className="skin-band" aria-hidden="true" />
    </div>
  );
}
