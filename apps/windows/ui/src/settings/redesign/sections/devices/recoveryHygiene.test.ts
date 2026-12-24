import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";

// The account recovery words are the key. The screen that shows them must not put them anywhere but the grid, the QR,
// the printed page and the shell's own "Copy words" command (which keeps them out of clipboard history and clears them).
const files = ["RecoveryKeyFlow.tsx", "ConfirmKeyFlow.tsx", "recoveryKeyModel.ts", "RestoreFlow.tsx", "restoreModel.ts", "RestoreEntryCard.tsx"];

describe("the Recovery screen's files keep the words to themselves", () => {
  for (const name of files) {
    const source = readFileSync(new URL(`./${name}`, import.meta.url), "utf8");
    it(`${name} never uses the web clipboard, storage, logging or the address bar`, () => {
      for (const banned of ["navigator.clipboard", "localStorage", "sessionStorage", "console.", "document.cookie", "location.hash", "history.pushState", "indexedDB"]) {
        expect(source, `${name} uses ${banned}`).not.toContain(banned);
      }
    });
  }
});
