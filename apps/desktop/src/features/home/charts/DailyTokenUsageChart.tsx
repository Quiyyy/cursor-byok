import type { EChartsCoreOption } from "echarts/core";
import { useMemo, useState } from "react";
import type { TokenUsageGranularity } from "../../../shared/api";
import { formatCompactInteger } from "../../../shared/utils/numberFormat";
import { ChartSection } from "./ChartSection";
import { EChart } from "./EChart";
import { useCssVariables } from "./useCssVariables";
import styles from "./DailyTokenUsageChart.module.scss";

export type DailyTokenUsage = {
  bucketStartMs: number;
  inputTokens: number;
  cacheReadTokens: number;
  cacheWriteTokens: number;
  outputTokens: number;
};

type SeriesKey = Exclude<keyof DailyTokenUsage, "bucketStartMs">;

const SERIES = [
  { key: "inputTokens", color: "--oa-chart-1" },
  { key: "cacheReadTokens", color: "--oa-chart-2" },
  { key: "cacheWriteTokens", color: "--oa-chart-3" },
  { key: "outputTokens", color: "--oa-chart-4" },
] as const satisfies ReadonlyArray<{ key: SeriesKey; color: string }>;

const CSS_VARIABLES = [
  ...SERIES.map(({ color }) => color),
  "--vscode-descriptionForeground",
  "--vscode-sideBar-border",
  "--vscode-list-hoverBackground",
  "--token-chart-font-size",
] as const;

const BAR_RADIUS = 3;

function seriesLabel(key: SeriesKey) {
  if (key === "inputTokens") return t("输入");
  if (key === "cacheReadTokens") return t("缓存读取");
  if (key === "cacheWriteTokens") return t("缓存写入");
  return t("输出");
}

function pad(value: number) {
  return String(value).padStart(2, "0");
}

function formatAxisLabel(bucketStartMs: number, granularity: TokenUsageGranularity) {
  const value = new Date(bucketStartMs);
  if (granularity === "minute") return `${pad(value.getHours())}:${pad(value.getMinutes())}`;
  if (granularity === "hour") return `${pad(value.getHours())}:00`;
  return `${value.getUTCMonth() + 1}/${value.getUTCDate()}`;
}

function formatTooltipTime(bucketStartMs: number, granularity: TokenUsageGranularity) {
  const value = new Date(bucketStartMs);
  if (granularity === "day") return `${value.getUTCMonth() + 1}/${value.getUTCDate()}`;
  return `${value.getMonth() + 1}/${value.getDate()} ${pad(value.getHours())}:${pad(value.getMinutes())}`;
}

function totalTokens(bucket: DailyTokenUsage) {
  return SERIES.reduce((sum, { key }) => sum + bucket[key], 0);
}

function swatch(color: string) {
  return `<span style="display:inline-block;width:8px;height:8px;margin-right:6px;border-radius:2px;background:var(${color});vertical-align:middle"></span>`;
}

export function DailyTokenUsageChart({ data, granularity }: { data: DailyTokenUsage[]; granularity: TokenUsageGranularity }) {
  const theme = useCssVariables(CSS_VARIABLES);
  const [hidden, setHidden] = useState<SeriesKey[]>([]);
  const [hovered, setHovered] = useState(false);

  const option = useMemo<EChartsCoreOption | null>(() => {
    if (!theme) return null;
    const fontSize = Number.parseFloat(theme["--token-chart-font-size"]);
    const muted = theme["--vscode-descriptionForeground"];
    const hairline = theme["--vscode-sideBar-border"];
    // Round only the top-most non-empty segment of each stacked bar.
    const visible = SERIES.filter(({ key }) => !hidden.includes(key));
    const totals = data.map(totalTokens).filter((total) => total > 0);
    const average = totals.length ? totals.reduce((sum, total) => sum + total, 0) / totals.length : 0;
    const topSeries = data.map((bucket) => visible.reduce((top, { key }, index) => bucket[key] > 0 ? index : top, -1));
    return {
      animationDuration: 300,
      animationEasing: "cubicOut",
      grid: { top: 8, right: 0, bottom: 0, left: 0 },
      tooltip: {
        trigger: "axis",
        confine: true,
        backgroundColor: "var(--vscode-editorHoverWidget-background)",
        borderColor: "var(--vscode-editorHoverWidget-border)",
        textStyle: { color: "var(--vscode-foreground)" },
        extraCssText: "border-radius: var(--oa-overlay-radius); box-shadow: var(--oa-dropdown-shadow); font-size: var(--token-chart-font-size); line-height: 1.6;",
        axisPointer: { type: "shadow", shadowStyle: { color: theme["--vscode-list-hoverBackground"] } },
        formatter: (params: unknown) => {
          const first = (params as Array<{ dataIndex: number }>)[0];
          if (!first || !data[first.dataIndex]) return "";
          const bucket = data[first.dataIndex];
          return [
            `${formatTooltipTime(bucket.bucketStartMs, granularity)} · ${formatCompactInteger(totalTokens(bucket))}`,
            ...[...SERIES].reverse().map(({ key, color }) => `${swatch(color)}${seriesLabel(key)}  ${formatCompactInteger(bucket[key])}`),
          ].join("<br/>");
        },
      },
      xAxis: {
        type: "category",
        data: data.map(({ bucketStartMs }) => bucketStartMs),
        axisTick: { show: false },
        axisLine: { lineStyle: { color: hairline } },
        axisLabel: {
          hideOverlap: true,
          color: muted,
          fontSize,
          margin: 10,
          formatter: (_value: string, index: number) => formatAxisLabel(data[index].bucketStartMs, granularity),
        },
      },
      yAxis: {
        type: "value",
        min: 0,
        splitNumber: 3,
        axisLabel: { color: muted, fontSize, formatter: (value: number) => value === 0 ? "" : formatCompactInteger(value) },
        splitLine: { lineStyle: { color: hairline } },
      },
      series: visible.map(({ key, color }, seriesIndex) => ({
        name: seriesLabel(key),
        type: "bar",
        stack: "tokens",
        barMaxWidth: 16,
        itemStyle: { color: theme[color] },
        emphasis: { disabled: true },
        markLine: hovered && average > 0 && seriesIndex === visible.length - 1 ? {
          silent: true, symbol: "none", data: [{ yAxis: average }],
          lineStyle: { color: muted, type: "dashed" }, label: { formatter: t("平均"), position: "insideStartTop" },
        } : undefined,
        data: data.map((bucket, index) => ({
          value: bucket[key],
          itemStyle: topSeries[index] === seriesIndex ? { borderRadius: [BAR_RADIUS, BAR_RADIUS, 0, 0] } : undefined,
        })),
      })),
    };
  }, [data, granularity, theme, hidden, hovered]);

  const legend = <div className={styles.legend}>
    {SERIES.map(({ key, color }) => <button key={key} type="button" aria-pressed={!hidden.includes(key)}
      onClick={() => setHidden((current) => current.includes(key) ? current.filter((id) => id !== key) : [...current, key])}>
      <i style={{ background: `var(${color})` }} />{seriesLabel(key)}
    </button>)}
  </div>;

  return <ChartSection title={t("Token 用量")} aside={legend}>
    <div className={styles.root}>
      {option && <EChart option={option} className={styles.chart} onMouseEnter={() => setHovered(true)} onMouseLeave={() => setHovered(false)} />}
    </div>
  </ChartSection>;
}
