import React, { useEffect, useMemo } from "react";
import { isTauri } from "@tauri-apps/api/core";
import { getCurrentWebviewWindow } from "@tauri-apps/api/webviewWindow";
import { HudWindow } from "./HudWindow";
import { OnboardingWindow } from "./OnboardingWindow";
import { OverlayWindow } from "./OverlayWindow";
import { SettingsWindow } from "./SettingsWindow";
import { initOpenfallEvents } from "./useOpenfallStore";

type OpenfallWindowLabel = "hud" | "overlay" | "onboarding" | "settings";

function resolveWindowLabel(): OpenfallWindowLabel {
  if (isTauri()) {
    try {
      const label = getCurrentWebviewWindow().label;
      if (
        label === "hud" ||
        label === "overlay" ||
        label === "onboarding" ||
        label === "settings"
      ) {
        return label;
      }
    } catch {
      // Fall back to query param
    }
  }

  if (typeof window !== "undefined") {
    const param = new URLSearchParams(window.location.search).get("window");
    if (
      param === "hud" ||
      param === "overlay" ||
      param === "onboarding" ||
      param === "settings"
    ) {
      return param;
    }
  }

  return "hud";
}

export const App: React.FC = () => {
  const windowLabel = useMemo(() => resolveWindowLabel(), []);

  useEffect(() => {
    document.documentElement.dataset.window = windowLabel;
    let cleanup: (() => void) | undefined;
    let cancelled = false;

    void initOpenfallEvents().then((fn) => {
      if (cancelled) {
        fn();
      } else {
        cleanup = fn;
      }
    });

    return () => {
      cancelled = true;
      cleanup?.();
    };
  }, [windowLabel]);

  switch (windowLabel) {
    case "overlay":
      return <OverlayWindow />;
    case "onboarding":
      return <OnboardingWindow />;
    case "settings":
      return <SettingsWindow />;
    case "hud":
    default:
      return <HudWindow />;
  }
};

export default App;
