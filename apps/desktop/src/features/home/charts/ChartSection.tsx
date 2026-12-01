import type { ReactNode } from "react";
import styles from "./ChartSection.module.scss";

export function ChartSection({ title, aside, children }: { title: string; aside?: ReactNode; children: ReactNode }) {
  return <section className={styles.root} aria-label={title}>
    <header className={styles.header}>
      <h2 className={styles.title}>{title}</h2>
      {aside}
    </header>
    {children}
  </section>;
}
