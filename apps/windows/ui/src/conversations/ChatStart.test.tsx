import { describe, expect, it } from "vitest";
import { greeting } from "./ChatStart";
import source from "./ChatStart.tsx?raw";
import list from "./ConversationsView.tsx?raw";

const t = (key: string) => key;

describe("the one chat view's top (P1)", () => {
  it("greets by the clock and names no one", () => {
    expect(greeting(9, t)).toBe("Good morning");
    expect(greeting(14, t)).toBe("Good afternoon");
    expect(greeting(21, t)).toBe("Good evening");
    expect(greeting(2, t)).toBe("Good evening");
  });

  it("offers core's starter prompts as questions that open a conversation", () => {
    expect(source).toContain("chatStarterPrompts()");
    expect(source).toContain("ask(p.query)");
    expect(source).toContain('startConversation({ kind: "everything" }, words)');
  });

  it("sits above the conversation list, which is the recent conversations, and drops the Today-only empty line", () => {
    expect(list).toContain("<ChatStart />");
    expect(list).not.toContain("Questions you continue from Today show up here.");
  });
});
