import type { MouseEvent } from "react";
import { openExternal } from "../api";

/** A meeting's join link. It opens in the person's browser: followed by the webview, it would replace the app's own page. */
export function ConferenceLink({ url }: { url: string }) {
  const open = (e: MouseEvent) => {
    e.preventDefault();
    void openExternal(url).catch(() => {});
  };
  return (
    // A middle click would ask the webview for a new window, which is not the browser either.
    <a href={url} onClick={open} onAuxClick={(e) => e.button === 1 && open(e)}>
      {url}
    </a>
  );
}
