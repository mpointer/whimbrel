// What must be saved before the page goes away. The notes desk registers itself here, so a button that ends the app (an update) can wait
// for it without knowing about notes.

let saver: (() => Promise<boolean>) | null = null;

export function setSaver(save: (() => Promise<boolean>) | null): void {
  saver = save;
}

/** False when something could not be saved: the page must stay. */
export const saveBeforeLeaving = (): Promise<boolean> => saver?.() ?? Promise.resolve(true);
