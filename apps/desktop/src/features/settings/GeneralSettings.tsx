import { useEffect, useState } from "react";
import { setLocalePreference, useI18n, type LocalePreference } from "../../i18n/store";
import {
  hasDockVisibilitySetting,
  hasNativeAppLifecycle,
  readAutostart,
  readDesktopSettings,
  writeAutostart,
  writeDockIconVisibility,
  writeSilentStart,
} from "../../shared/native/appLifecycle";
import { settingsStore, useSettingsStore } from "./state";
import { themeOptions, type ThemeId } from "../../shared/theme/theme";
import { useMessage } from "../../shared/ui/message";
import { Switch } from "../../shared/ui/Switch";
import { errorText, SegmentedControl, SettingsGroup, SettingsRow, SettingsSelect } from "./SettingsGroup";

export function GeneralSettings() {
  return <>
    <AppearanceGroup />
    <StartupGroup />
  </>;
}

function AppearanceGroup() {
  const { theme } = useSettingsStore();
  const { preference } = useI18n();
  return <SettingsGroup title={t("外观")}>
    <SettingsRow label={t("主题")}>
      <SegmentedControl<ThemeId>
        value={theme}
        ariaLabel={t("主题")}
        options={themeOptions.map(({ id }) => ({ value: id, label: id === "default-dark" ? t("暗色") : t("亮色") }))}
        onChange={(id) => settingsStore.selectTheme(id)}
      />
    </SettingsRow>
    <SettingsRow label={t("语言")}>
      <SettingsSelect
        value={preference}
        ariaLabel={t("语言")}
        options={[
          { value: "system", label: t("跟随系统") },
          { value: "zh-CN", label: "简体中文" },
          { value: "en-US", label: "English" },
          { value: "pt-BR", label: "Português (Brasil)" },
        ]}
        onChange={(value) => setLocalePreference(value as LocalePreference)}
      />
    </SettingsRow>
  </SettingsGroup>;
}

function StartupGroup() {
  const message = useMessage();
  const native = hasNativeAppLifecycle();
  const [autostart, setAutostart] = useState(false);
  const [silentStart, setSilentStart] = useState(false);
  const [dockIconVisible, setDockIconVisible] = useState(true);
  const [busy, setBusy] = useState(native);

  useEffect(() => {
    if (!native) return;
    let disposed = false;
    const loadAutostart = readAutostart()
      .then((enabled) => { if (!disposed) setAutostart(enabled); })
      .catch((cause: unknown) => message(errorText(cause)));
    const loadDesktopSettings = readDesktopSettings()
      .then((settings) => {
        if (disposed) return;
        setSilentStart(settings.silent_start);
        setDockIconVisible(settings.show_dock_icon);
      })
      .catch(() => {});
    void Promise.all([loadAutostart, loadDesktopSettings]).finally(() => { if (!disposed) setBusy(false); });
    return () => { disposed = true; };
  }, [message, native]);

  const run = async (action: () => Promise<void>) => {
    try {
      setBusy(true);
      await action();
    } catch (cause) {
      message(errorText(cause));
    } finally {
      setBusy(false);
    }
  };

  return <SettingsGroup title={t("启动")}>
    <SettingsRow label={t("开机启动")}>
      <Switch
        checked={autostart}
        disabled={!native || busy}
        label={t("开机启动")}
        onChange={(enabled) => void run(async () => {
          await writeAutostart(enabled);
          setAutostart(await readAutostart());
        })}
      />
    </SettingsRow>
    {autostart && <SettingsRow label={t("静默启动")}>
      <Switch
        checked={silentStart}
        disabled={!native || busy}
        label={t("静默启动")}
        onChange={(enabled) => void run(async () => {
          await writeSilentStart(enabled);
          setSilentStart(enabled);
        })}
      />
    </SettingsRow>}
    {hasDockVisibilitySetting() && <SettingsRow label={t("Dock 图标")}>
      <Switch
        checked={dockIconVisible}
        disabled={busy}
        label={t("Dock 图标")}
        onChange={(visible) => void run(async () => {
          await writeDockIconVisibility(visible);
          setDockIconVisible(visible);
        })}
      />
    </SettingsRow>}
  </SettingsGroup>;
}
