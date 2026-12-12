import { useCallback, useEffect, useLayoutEffect, useRef, useState } from "react";
import type { IconifyIcon } from "@iconify/react/offline";
import KeepAliveRouteOutlet from "keepalive-for-react-router";
import { NavLink, useLocation } from "react-router-dom";
import { api } from "../shared/api";
import { PageLayout } from "./layout/PageLayout";
import controls from "../shared/ui/Controls.module.scss";
import { Icon } from "../shared/ui/Icon";
import { TooltipTrigger } from "../shared/ui/TooltipTrigger";
import { callsIcon, codeIcon, gearIcon, helpIcon, modelsIcon, overviewIcon, pluginsIcon } from "../shared/ui/icons";
import { useMessage } from "../shared/ui/message";
import { initializeApp, refreshPage } from "./refresh";
import { modelChoices } from "../features/models/choices";
import { invalidateOverview } from "../features/home/useOverview";
import { useModelsStore } from "../features/models/state";
import { usePluginsStore } from "../features/plugins/state";
import { useSettingsStore } from "../features/settings/state";
import { refreshLineIcon } from "../shared/ui/icons";
import { useUpdateStore } from "../shared/store/updateStore";
import styles from "./AppLayout.module.scss";
import { CursorTakeover } from "../features/cursor/CursorTakeover";
import { PageActionsTarget } from "./PageActions";

const keptAlivePages = ["/", "/calls", "/settings", "/models", "/providers", "/cursor-service"];
const tutorialReadStorageKey = "cursor-byok:tutorial-read";
const tutorialUrl = "https://github.com/Quiyyy/cursor-byok/blob/main/README-CN.md";
const FOCUS_REFRESH_INTERVAL_MS = 15_000;

export function AppLayout() {
  const { availableVersion } = useUpdateStore();
  const message = useMessage();
  const location = useLocation();
  const [leftActionTarget, setLeftActionTarget] = useState<HTMLDivElement | null>(null);
  const [rightActionTarget, setRightActionTarget] = useState<HTMLDivElement | null>(null);
  const [tutorialRead, setTutorialRead] = useState(() => {
    try {
      return localStorage.getItem(tutorialReadStorageKey) === "true";
    } catch {
      return false;
    }
  });
  const [filterTarget, setFilterTarget] = useState<HTMLDivElement | null>(null);
  const { error: modelError } = useModelsStore();
  const { error: pluginError } = usePluginsStore();
  const { error: settingsError } = useSettingsStore();
  const { error: choicesError } = modelChoices.useSnapshot();
  const retryVisible = (location.pathname === "/settings" && (choicesError || settingsError))
    || (location.pathname === "/models" && (modelError || choicesError)) || (location.pathname === "/providers" && pluginError);
  const lastFocusRefresh = useRef(Date.now());
  const visited = useRef(new Set<string>());
  useEffect(() => { void initializeApp(); }, []);
  useLayoutEffect(() => {
    const path = location.pathname;
    if (path === "/calls" || visited.current.has(path)) return;
    visited.current.add(path);
    void refreshPage(path);
  }, [location.pathname]);
  const pages: { path: string; label: string; icon: IconifyIcon }[] = [
    { path: "/", label: t("概览"), icon: overviewIcon },
    { path: "/calls", label: t("调用"), icon: callsIcon },
    { path: "/models", label: t("模型"), icon: modelsIcon },
    { path: "/providers", label: t("插件"), icon: pluginsIcon },
    { path: "/cursor-service", label: t("适配"), icon: codeIcon },
  ];

  // Data refreshes when the window regains focus instead of via a manual button.
  useEffect(() => {
    const refreshOnFocus = () => {
      if (document.visibilityState !== "visible") return;
      const now = Date.now();
      if (now - lastFocusRefresh.current < FOCUS_REFRESH_INTERVAL_MS) return;
      lastFocusRefresh.current = now;
      if (location.pathname === "/") invalidateOverview();
      else if (location.pathname !== "/calls") void refreshPage(location.pathname);
    };
    window.addEventListener("focus", refreshOnFocus);
    document.addEventListener("visibilitychange", refreshOnFocus);
    return () => {
      window.removeEventListener("focus", refreshOnFocus);
      document.removeEventListener("visibilitychange", refreshOnFocus);
    };
  }, [location.pathname]);

  const openTutorial = useCallback(() => {
    void api.openExternalUrl(tutorialUrl)
      .then(() => {
        setTutorialRead(true);
        try {
          localStorage.setItem(tutorialReadStorageKey, "true");
        } catch {
          // Read state remains valid for the current session when storage is unavailable.
        }
      })
      .catch((cause) => message(cause instanceof Error ? cause.message : String(cause)));
  }, [message]);

  return <PageLayout className={styles.root}>
    <aside className={styles.sidebar}>
      <nav className={styles.navigation} aria-label={t("主菜单")}>
        {pages.map((page) => <NavLink key={page.path} to={page.path} end={page.path === "/"} className={styles.navItem}>
          <Icon icon={page.icon} size="1.25em" />
          <span>{page.label}</span>
        </NavLink>)}
      </nav>
      <div className={styles.sidebarFooter}>
        <CursorTakeover />
        <div className={styles.footerRow}>
          <NavLink to="/settings" className={styles.navItem}>
            <Icon icon={gearIcon} size="1.25em" />
            <span>{t("设置")}</span>
            {availableVersion && <span className={styles.indicatorDot} aria-label={t("有新版本")} />}
          </NavLink>
          <TooltipTrigger label={t("使用教程")}>
            <button type="button" className={`${controls.iconButton} ${styles.helpButton}`} aria-label={t("使用教程")} onClick={openTutorial}>
              <Icon icon={helpIcon} size="1.25em" />
              {!tutorialRead && <span className={styles.indicatorDot} aria-hidden="true" />}
            </button>
          </TooltipTrigger>
        </div>
      </div>
    </aside>
    <main className={styles.content}>
      <div className={styles.actionRegion}>
        <div ref={setLeftActionTarget} className={styles.pageActions} />
        <div ref={setRightActionTarget} className={styles.pageActions} />
        {retryVisible && <button type="button" className={controls.iconButton} aria-label={t("刷新")} onClick={() => void refreshPage(location.pathname)}><Icon icon={refreshLineIcon} /></button>}
      </div>
      <div ref={setFilterTarget} className={styles.filterRegion} />
      <PageActionsTarget.Provider value={{ left: leftActionTarget, right: rightActionTarget, filters: filterTarget }}>
        <KeepAliveRouteOutlet
          activeCacheKey={location.pathname}
          include={keptAlivePages}
          max={keptAlivePages.length}
          enableActivity
          containerClassName={styles.keepAliveContainer}
          cacheNodeClassName={styles.keepAlivePage}
        />
      </PageActionsTarget.Provider>
    </main>
  </PageLayout>;
}
