import { isValidElement, type ReactElement, type ReactNode } from "react";
import { describe, expect, it } from "vitest";
import { askOrStart, ResumeChoices } from "./useResume";

const buttons = (node: ReactNode): ReactElement<{ onClick: () => void; children: ReactNode }>[] => {
  if (Array.isArray(node)) return node.flatMap(buttons);
  if (!isValidElement<{ onClick: () => void; children: ReactNode }>(node)) return [];
  return node.type === "button" ? [node] : buttons(node.props.children);
};

describe("resuming a meeting", () => {
  const run = async (edited: boolean) => {
    const asked: number[] = [];
    const started: [number, boolean][] = [];
    await askOrStart(7, () => Promise.resolve(edited), (id) => asked.push(id), (id, replace) => started.push([id, replace]));
    return { asked, started };
  };

  it("starts straight away with no edits, and asks first with them", async () => {
    expect(await run(false)).toEqual({ asked: [], started: [[7, false]] });
    expect(await run(true)).toEqual({ asked: [7], started: [] });
  });

  it("answers keep with false, replace with true, and cancel with neither", () => {
    const calls: string[] = [];
    const found = buttons(ResumeChoices({ answer: (replace) => calls.push(`answer ${replace}`), cancel: () => calls.push("cancel") }));
    expect(found.map((b) => b.props.children)).toEqual(["Keep my edits", "Replace with the new summary", "Cancel"]);
    found.forEach((b) => b.props.onClick());
    expect(calls).toEqual(["answer false", "answer true", "cancel"]);
  });
});
