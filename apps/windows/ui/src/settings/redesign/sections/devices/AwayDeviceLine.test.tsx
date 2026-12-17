import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";
import { AwayDeviceText } from "./AwayDeviceLine";

describe("AwayDeviceText", () => {
  it("names the Mac Away Mode runs on", () => {
    expect(renderToStaticMarkup(<AwayDeviceText device="Work Mac" />)).toContain("Away Mode runs on Work Mac.");
  });

  it("shows nothing when no device is chosen", () => {
    expect(renderToStaticMarkup(<AwayDeviceText device={null} />)).toBe("");
  });
});
