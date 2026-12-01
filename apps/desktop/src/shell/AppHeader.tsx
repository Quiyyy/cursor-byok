import type { DesktopPlatform } from "../shared/native/platform";
import archIconUrl from "../../src-tauri/icons/icon-small.svg?no-inline";
import { WindowControls } from "./WindowControls";
import { MacTrafficLights } from "./MacTrafficLights";
import styles from "./AppHeader.module.scss";

type AppHeaderProps = {
  platform: DesktopPlatform;
  nativeDesktop: boolean;
};

export function AppHeader({ platform, nativeDesktop }: AppHeaderProps) {
  const showMacTrafficLights = !nativeDesktop && platform === "macos";
  const showNativeUi = nativeDesktop && platform !== "macos";
  return <header className={styles.root} data-macos={platform === "macos" || undefined}>
    <div className={styles.dragLayer} data-tauri-drag-region aria-hidden="true" />
    <div className={styles.uiLayer}>
      {showMacTrafficLights && <MacTrafficLights />}
      {platform !== "macos" && <span className={styles.identity}>
        <svg className={styles.mark} viewBox="0 0 64 64" aria-hidden="true" focusable="false">
          <use href={`${archIconUrl}#arch`} />
        </svg>
        Cursor BYOK
        {document.documentElement.dataset.demo && <span className={styles.demo}>{t("演示模式")}</span>}
      </span>}
      {showNativeUi && <WindowControls />}
    </div>
  </header>;
}
