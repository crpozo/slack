import { StrictMode, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import App from "./App";
import { CallPipPage } from "./components/CallPipPage";
import { UpdateBanner } from "./components/UpdateBanner";
import { NATIVE_CALL_PATH } from "./lib/nativeCall";
import { PIP_PATH } from "./lib/pipTauri";
import { configureAuth } from "./lib/auth";
import { CALL_PATH_PREFIX } from "./lib/externalCall";
import { registerServiceWorker } from "./lib/push";
import { loadConfig } from "./lib/config";
import { installAudioUnlock } from "./lib/sounds";
import { configureTasksApi } from "./lib/tasksApi";
import { installCleanCopy } from "./lib/cleanCopy";
import { applyTheme } from "./lib/theme";
import { installExternalLinks } from "./lib/external";
import "./styles.css";

// The one dark look, and native glass in the desktop app (index.html set `dark` before paint).
applyTheme();
// Phase 82: what is copied from the app pastes clean elsewhere (no dark-theme colours).
installCleanCopy();
// Browsers block audio until a user gesture: arm notification sounds on the first one.
installAudioUnlock();
// Desktop app: links to other sites open in the OS's browser, never inside the app.
installExternalLinks();

const rootElement = document.getElementById("root");
if (!rootElement) throw new Error("#root not found");
const root = createRoot(rootElement);
const render = (node: ReactNode) => root.render(<StrictMode>{node}</StrictMode>);

if (location.pathname === PIP_PATH) {
  // The desktop app's small call window: fed by the main window over Tauri
  // events, so it needs neither the config nor a session of its own.
  render(<CallPipPage />);
} else {
  try {
    const config = await loadConfig();
    if (location.pathname === NATIVE_CALL_PATH) {
      // The native Windows app's call window (apps/windows): the call and nothing else. Only
      // that app gives it a session; opened in a browser it has nothing to show.
      configureTasksApi(config.tasksUrl ?? null);
      const { NativeCallPage } = await import("./components/NativeCallPage");
      render(<NativeCallPage />);
    } else if (location.pathname.startsWith(CALL_PATH_PREFIX)) {
      // Phase 59: a call link. Only the call: no session, no chat, no app around it.
      const { ExternalCallPage } = await import("./components/ExternalCallPage");
      render(<ExternalCallPage wsUrl={config.wsUrl} />);
    } else {
      configureAuth(config.userPoolId, config.userPoolClientId);
      configureTasksApi(config.tasksUrl ?? null);
      render(
        <>
          {/* Over every screen: a deploy since this tab loaded offers a reload (Phase 39b). */}
          <UpdateBanner />
          <App config={config} />
        </>,
      );
      // Notifications and their clicks go through the service worker; registering never blocks the app.
      void registerServiceWorker();
    }
  } catch (err: unknown) {
    render(
      <div className="flex h-full items-center justify-center p-6">
        <p className="max-w-md rounded-lg border border-error/40 bg-error/10 p-4 text-sm text-ink">
          Incomplete configuration: {err instanceof Error ? err.message : String(err)}
        </p>
      </div>,
    );
  }
}
