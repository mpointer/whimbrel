import { describe, expect, it } from "vitest";
import { accessToken, TOKEN_META_KEY } from "../src/token.js";

describe("accessToken", () => {
  it("uses the call's own token first", () => {
    expect(accessToken({ [TOKEN_META_KEY]: "per-call" }, "X_TOKEN", { X_TOKEN: "env" })).toBe("per-call");
  });

  it("falls back to the environment, as the Mac and Claude Desktop start it", () => {
    expect(accessToken(undefined, "X_TOKEN", { X_TOKEN: "env" })).toBe("env");
    expect(accessToken({}, "X_TOKEN", { X_TOKEN: "env" })).toBe("env");
    expect(accessToken({ [TOKEN_META_KEY]: "" }, "X_TOKEN", { X_TOKEN: "env" })).toBe("env");
  });

  it("names the missing variable and never echoes a token", () => {
    expect(() => accessToken({ [TOKEN_META_KEY]: 42 }, "X_TOKEN", {})).toThrow("X_TOKEN is not set");
  });
});
