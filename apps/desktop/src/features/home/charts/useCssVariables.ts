import { useLayoutEffect, useState } from "react";
import { useSettingsStore } from "../../settings/state";

/**
 * Resolves root theme CSS custom properties for canvas renderers, which cannot read `var()`.
 * Reads from the document root (pages may first render into a detached keep-alive container)
 * and re-resolves whenever the app theme changes.
 */
export function useCssVariables<T extends string>(names: readonly T[]) {
  const { theme } = useSettingsStore();
  const [values, setValues] = useState<Record<T, string> | null>(null);

  useLayoutEffect(() => {
    const style = getComputedStyle(document.documentElement);
    setValues(Object.fromEntries(names.map((name) => [name, style.getPropertyValue(name).trim()])) as Record<T, string>);
  }, [theme, names]);

  return values;
}
