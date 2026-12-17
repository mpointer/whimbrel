import { useEffect, useState } from "react";
import { awayDeviceLabel } from "../../../../api";
import { t } from "../../../../l10n";
import "./devices.css";

/** Away Mode is a Mac feature; this only says which Mac runs it (issue 1283). Nothing until one is chosen. */
export function AwayDeviceLine() {
  const [device, setDevice] = useState<string | null>(null);
  useEffect(() => {
    const refresh = () => void awayDeviceLabel().then(setDevice, () => {});
    refresh();
    window.addEventListener("focus", refresh);
    return () => window.removeEventListener("focus", refresh);
  }, []);
  return <AwayDeviceText device={device} />;
}

export function AwayDeviceText({ device }: { device: string | null }) {
  if (!device) return null;
  return <p className="rs-devconn-away">{t("Away Mode runs on {device}.", { device })}</p>;
}
