import { useEffect, useState } from "react";
import { currentAppVersion, hasNativeAppLifecycle } from "../../shared/native/appLifecycle";
import { updateStore, useUpdateStore } from "../../shared/store/updateStore";
import { Button } from "../../shared/ui/Button";
import controls from "../../shared/ui/Controls.module.scss";
import { Icon } from "../../shared/ui/Icon";
import { loaderIcon } from "../../shared/ui/icons";
import { useMessage } from "../../shared/ui/message";
import { errorText, ExternalLinkButton, SettingsGroup, SettingsRow } from "./SettingsGroup";
import styles from "./AboutSettings.module.scss";

const TUTORIAL_URL = "https://github.com/Quiyyy/cursor-byok/blob/main/README-CN.md";
const GITHUB_URL = "https://github.com/Quiyyy/cursor-byok";

export function AboutSettings() {
  return <>
    <AppVersion />
    <SettingsGroup title={t("帮助")}>
      <SettingsRow label={t("使用教程")}><ExternalLinkButton url={TUTORIAL_URL} label={t("使用教程")} /></SettingsRow>
      <SettingsRow label="GitHub"><ExternalLinkButton url={GITHUB_URL} label="GitHub" /></SettingsRow>
    </SettingsGroup>
  </>;
}

function AppVersion() {
  const message = useMessage();
  const native = hasNativeAppLifecycle();
  const { availableVersion, checking, installing } = useUpdateStore();
  const [version, setVersion] = useState("…");

  useEffect(() => {
    let disposed = false;
    void currentAppVersion().then((next) => { if (!disposed) setVersion(next); });
    return () => { disposed = true; };
  }, []);

  const check = async () => {
    try {
      if (!await updateStore.check()) message(t("当前已是最新版本"));
    } catch (cause) {
      message(t("检查更新失败：{error}", { error: errorText(cause) }));
    }
  };

  const install = async () => {
    try {
      await updateStore.install();
    } catch (cause) {
      message(t("安装更新失败：{error}", { error: errorText(cause) }));
    }
  };

  const busy = checking || installing;
  return <div className={styles.app}>
    <div className={styles.name}>Cursor BYOK</div>
    <div className={styles.version}>{version}</div>
    <Button
      className={styles.update}
      variant={availableVersion ? "primary" : "secondary"}
      disabled={!native || busy}
      onClick={() => void (availableVersion ? install() : check())}
    >
      {busy && <Icon icon={loaderIcon} className={controls.spin} />}
      {installing
        ? t("更新中…")
        : checking
          ? t("检查中…")
          : availableVersion
            ? t("更新到 {version}", { version: availableVersion })
            : t("检查更新")}
    </Button>
  </div>;
}
