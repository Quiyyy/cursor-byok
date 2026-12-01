import styles from "./TextTabs.module.scss";

export type TextTabOption<T extends string> = { value: T; label: string };

/** Single-choice text tabs for page-level filters and view switches. */
export function TextTabs<T extends string>({ options, value, ariaLabel, onChange }: {
  options: TextTabOption<T>[];
  value: T | null;
  ariaLabel: string;
  onChange: (value: T) => void;
}) {
  return <div className={styles.root} role="radiogroup" aria-label={ariaLabel}>
    {options.map((option) => <button
      key={option.value}
      type="button"
      role="radio"
      aria-checked={option.value === value}
      onClick={() => onChange(option.value)}
    >{option.label}</button>)}
  </div>;
}
