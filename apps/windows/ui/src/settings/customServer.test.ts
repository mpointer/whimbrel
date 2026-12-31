import { describe, expect, it } from "vitest";
import type { RoutingSettings } from "../generated/types";
import { providerFailureReason } from "../errors";
import { hasHostedProvider, hostedNotice } from "./aiModel";
import { addressIsThisPc, checkLine, contextTokensFrom, customOnThisPc, customSetUp, hostOf, sendsUnencrypted } from "./customServer";

const at = (customBaseUrl: string, customModel = "m") => ({ customBaseUrl, customModel });

describe("a custom server's address", () => {
  it("is this PC only when it says so", () => {
    for (const a of ["http://localhost:8080", "localhost:8080/v1", "127.0.0.1:1234", "http://[::1]:8080", "https://LOCALHOST", "http://api.localhost:1"]) expect(addressIsThisPc(a), a).toBe(true);
    for (const a of ["", "192.168.1.9:8080", "https://models.example.com", "http://localhost.example.com", "127.0.0.1.example.com", "not an address"]) expect(addressIsThisPc(a), a).toBe(false);
  });

  it("is set up with an address and a model, and a cloud model is not on this PC", () => {
    expect(customSetUp(at("localhost:8080"))).toBe(true);
    expect(customSetUp(at("localhost:8080", " "))).toBe(false);
    expect(customSetUp(at(""))).toBe(false);
    expect(hostOf("ftp://localhost")).toBeNull();
    expect(customOnThisPc(at("localhost:11434", "big:120b-cloud"))).toBe(false);
  });

  it("warns about http only when the text leaves this PC", () => {
    expect(sendsUnencrypted("http://localhost:8080")).toBe(false);
    expect(sendsUnencrypted("192.168.1.9:8080")).toBe(true);
    expect(sendsUnencrypted("https://models.example.com")).toBe(false);
  });

  it("says where a checked server is, without a count when it sent no list", () => {
    expect(checkLine({ place: "thisComputer", models: ["a"], problem: null })).toBe("This server is on this PC. Models found: 1.");
    expect(checkLine({ place: "public", models: [], problem: "noModelList" })).toBe("This server is at a public address.");
  });
});

describe("the AI settings with a custom server", () => {
  const routing = (r: Partial<RoutingSettings>) => ({ preferredProvider: "custom", localOnly: false, ...at("localhost:8080"), ...r }) as RoutingSettings;

  it("say when Ollama answers instead, and what Local-only mode uses", () => {
    expect(hostedNotice(routing({}), [])).toBeNull();
    expect(hostedNotice(routing({ customModel: "" }), [])).toContain("requests go to Ollama for now");
    expect(hostedNotice(routing({ localOnly: true }), [])).toContain("your custom server on this PC");
    expect(hostedNotice(routing({ localOnly: true, customBaseUrl: "192.168.1.9:8080" }), [])).toContain("Ollama on this PC");
    expect(hasHostedProvider(routing({}), [])).toBe(true);
    expect(hasHostedProvider(routing({ customBaseUrl: "" }), [])).toBe(false);
  });

  it("name it in errors, on this PC or not", () => {
    for (const provider of ["custom", "custom_local"]) {
      expect(providerFailureReason({ kind: "unauthorized", provider })).toBe("Custom server rejected the API key. Check it in Settings → AI.");
      expect(providerFailureReason({ kind: "network", provider })).toContain("couldn't reach your custom server");
    }
  });
});

describe("a custom server's context window box", () => {
  it("is a whole number of tokens above zero, and empty or zero is no setting", () => {
    expect(contextTokensFrom("131072")).toBe(131072);
    expect(contextTokensFrom(" 32768 ")).toBe(32768);
    for (const none of ["", "  ", "0"]) expect(contextTokensFrom(none), none).toBeNull();
    for (const bad of ["abc", "-4096", "1.5", "8k", "4294967296"]) expect(contextTokensFrom(bad), bad).toBeUndefined();
  });
});
