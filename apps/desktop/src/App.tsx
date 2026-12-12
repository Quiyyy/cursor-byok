import { lazy, Suspense, useEffect, useRef, type ReactNode } from "react";
import { HashRouter, Navigate, Route, Routes } from "react-router-dom";
import { TooltipProvider } from "./shared/ui/Tooltip";
import { MessageProvider } from "./shared/ui/MessageProvider";
import { useMessage } from "./shared/ui/message";
import { AppFrame } from "./shell/AppFrame";
import { AppLayout } from "./shell/AppLayout";
import { updateStore } from "./shared/store/updateStore";
import styles from "./App.module.scss";

const HomePage = lazy(() => import("./features/home/HomePage").then((module) => ({ default: module.HomePage })));
const CursorServicePage = lazy(() => import("./features/cursor/CursorServicePage").then((module) => ({ default: module.CursorServicePage })));
const CallsPage = lazy(() => import("./features/calls/CallsPage").then((module) => ({ default: module.CallsPage })));
const CallDetailsPage = lazy(() => import("./features/calls/CallDetailsPage").then((module) => ({ default: module.CallDetailsPage })));
const CursorSettingsPage = lazy(() => import("./features/models/CursorSettingsPage").then((module) => ({ default: module.CursorSettingsPage })));
const PluginManagementPage = lazy(() => import("./features/plugins/PluginManagementPage").then((module) => ({ default: module.PluginManagementPage })));
const SettingsPage = lazy(() => import("./features/settings/SettingsPage").then((module) => ({ default: module.SettingsPage })));

const AUTO_UPDATE_CHECK_INTERVAL_MS = 6 * 60 * 60 * 1_000;

function lazyRoute(element: ReactNode) {
  return <Suspense fallback={<div className={styles.routeFallback} aria-busy="true" />}>{element}</Suspense>;
}

export function App() {
  return (
    <TooltipProvider>
      <HashRouter>
        <Routes>
          <Route path="calls/:callId" element={lazyRoute(<CallDetailsPage />)} />
          <Route element={<AppFrame />}>
            <Route element={<AppLayout />}>
              <Route index element={lazyRoute(<HomePage />)} />
              <Route path="cursor-service" element={lazyRoute(<CursorServicePage />)} />
              <Route path="calls" element={lazyRoute(<CallsPage />)} />
              <Route path="models" element={lazyRoute(<CursorSettingsPage />)} />
              <Route path="providers" element={lazyRoute(<PluginManagementPage />)} />
              <Route path="settings" element={lazyRoute(<SettingsPage />)} />
            </Route>
            <Route path="*" element={<Navigate to="/" replace />} />
          </Route>
        </Routes>
      </HashRouter>
      <AppMessages />
    </TooltipProvider>
  );
}

function AppMessages() {
  const lastAutomaticUpdateCheckAt = useRef(0);
  const showMessage = useMessage();


  useEffect(() => {
    let disposed = false;
    const checkAutomatically = () => {
      const now = Date.now();
      if (now - lastAutomaticUpdateCheckAt.current < AUTO_UPDATE_CHECK_INTERVAL_MS) return;
      lastAutomaticUpdateCheckAt.current = now;
      const previousVersion = updateStore.getSnapshot().availableVersion;
      void updateStore.check().then((version) => {
        if (disposed || !version || version === previousVersion) return;
        showMessage(t("发现新版本 {version}，可在设置中安装", { version }), { duration: 6_000 });
      }).catch(() => {
        if (!disposed) lastAutomaticUpdateCheckAt.current = 0;
        // Automatic checks are best-effort; manual checks in Settings report errors.
      });
    };
    const checkWhenVisible = () => {
      if (document.visibilityState === "visible") checkAutomatically();
    };

    checkAutomatically();
    window.addEventListener("focus", checkAutomatically);
    window.addEventListener("online", checkAutomatically);
    document.addEventListener("visibilitychange", checkWhenVisible);
    const timer = window.setInterval(checkAutomatically, AUTO_UPDATE_CHECK_INTERVAL_MS);
    return () => {
      disposed = true;
      window.removeEventListener("focus", checkAutomatically);
      window.removeEventListener("online", checkAutomatically);
      document.removeEventListener("visibilitychange", checkWhenVisible);
      window.clearInterval(timer);
    };
  }, [showMessage]);

  return <MessageProvider />;
}
