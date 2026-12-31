import { describe, expect, it } from "vitest";
import { recentNotes } from "./RecentNotes";

const note = (id: string, editedMs: number, topicKeys: string[] = []) => ({ id, editedMs, createdMs: 0, title: id, preview: "", topicKeys });

describe("Recent notes", () => {
  const notes = [1, 2, 3, 4, 5, 6].map((n) => note(`n${n}`, n, n === 1 ? ["acme"] : []));

  it("lists the five edited last, newest first", () => {
    expect(recentNotes(notes, null).map((n) => n.id)).toEqual(["n6", "n5", "n4", "n3", "n2"]);
  });

  it("leaves out a note whose delete can still be undone", () => {
    expect(recentNotes(notes, null, "n6").map((n) => n.id)).toEqual(["n5", "n4", "n3", "n2", "n1"]);
  });

  it("keeps one client's notes alone", () => {
    expect(recentNotes(notes, "acme").map((n) => n.id)).toEqual(["n1"]);
  });
});
