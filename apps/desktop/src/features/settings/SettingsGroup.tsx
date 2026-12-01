import type { ComponentProps, ReactNode } from "react";
import { api } from "../../shared/api";
import { Card } from "../../shared/ui/Card";
import controls from "../../shared/ui/Controls.module.scss";
import { Icon, type IconProps } from "../../shared/ui/Icon";
import { externalIcon } from "../../shared/ui/icons";
import { useMessage } from "../../shared/ui/message";
import { Select } from "../../shared/ui/Select";
import styles from "./SettingsGroup.module.scss";

export function errorText(cause: unknown) {
  return cause instanceof Error ? cause.message : String(cause);
}

export function SettingsGroup({ title, note, action, footnote, children }: {
  title: string;
  note?: string;
  action?: ReactNode;
  footnote?: string;
  children: ReactNode;
}) {
  return <section className={styles.group}>
    <div className={styles.header}>
      <h2 className={styles.title}>{title}{note && <span className={styles.note}>{note}</span>}</h2>
      {action}
    </div>
    <Card>{children}</Card>
    {footnote && <small className={styles.footnote}>{footnote}</small>}
  </section>;
}

export function SettingsRow({ label, children }: { label: ReactNode; children: ReactNode }) {
  return <div className={styles.row}>
    <div className={styles.label}>{label}</div>
    <div className={styles.control}>{children}</div>
  </div>;
}

export function SettingsSelect(props: ComponentProps<typeof Select>) {
  return <div className={styles.select}><Select {...props} /></div>;
}

export function SegmentedControl<T extends string>({ value, options, ariaLabel, onChange }: {
  value: T;
  options: { value: T; label: string }[];
  ariaLabel: string;
  onChange: (value: T) => void;
}) {
  return <div className={styles.segmented} role="radiogroup" aria-label={ariaLabel}>
    {options.map((option) => <button
      key={option.value}
      type="button"
      role="radio"
      aria-checked={option.value === value}
      onClick={() => onChange(option.value)}
    >{option.label}</button>)}
  </div>;
}

export function RowIconButton({ icon, label, disabled, onClick }: {
  icon: IconProps["icon"];
  label: string;
  disabled?: boolean;
  onClick: () => void;
}) {
  return <button type="button" className={`${controls.iconButton} ${styles.iconButton}`} aria-label={label} disabled={disabled} onClick={onClick}>
    <Icon icon={icon} size="1.1em" />
  </button>;
}

export function ExternalLinkButton({ url, label }: { url: string; label: string }) {
  const message = useMessage();
  return <RowIconButton
    icon={externalIcon}
    label={label}
    onClick={() => void api.openExternalUrl(url).catch((cause: unknown) => message(errorText(cause)))}
  />;
}
