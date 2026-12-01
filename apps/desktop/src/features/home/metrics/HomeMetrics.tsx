import type { ReactNode } from "react";
import { formatCompactInteger, formatInteger } from "../../../shared/utils/numberFormat";
import { useSettingsStore } from "../../settings/state";
import { Card } from "../../../shared/ui/Card";
import { useTooltip } from "../../../shared/ui/Tooltip";
import styles from "./HomeMetrics.module.scss";

export type HomeMetricsData = {
  llmCalls: number;
  successfulCalls: number;
  failedCalls: number;
  tokenUsage: number;
  promptTokens: number;
  cacheReadTokens: number;
  cacheWriteTokens: number;
};

function formatMetricValue(value: number) {
  const full = formatInteger(value);
  const compact = formatCompactInteger(value);
  return full === compact ? full : `${full} (${compact})`;
}

function formatRate(value: number | null, digits = 2) {
  return value === null ? t("暂无数据") : `${(Math.max(0, Math.min(1, value)) * 100).toFixed(digits)}%`;
}

function calculateRate(numerator: number, denominator: number) {
  return denominator > 0 ? numerator / denominator : null;
}

function priceTokens(tokens: number, pricePerMillion: number) {
  return (tokens / 1_000_000) * pricePerMillion;
}

function formatUSD(value: number) {
  return `$${value.toFixed(2)}`;
}

function Metric({ label, value, detail }: { label: string; value: ReactNode; detail: string }) {
  const { show, hide } = useTooltip();
  const showDetail = (element: HTMLElement) => show({
    contextElement: element,
    getBoundingClientRect: () => element.getBoundingClientRect(),
  }, undefined, <div className={styles.tooltipText}>{detail}</div>);

  return <article
    className={styles.metric}
    tabIndex={0}
    onMouseEnter={(event) => showDetail(event.currentTarget)}
    onMouseLeave={hide}
    onFocus={(event) => showDetail(event.currentTarget)}
    onBlur={hide}
  >
    <div className={styles.value}>{value}</div>
    <div className={styles.label}>{label}</div>
  </article>;
}

export function HomeMetrics({ data }: { data: HomeMetricsData }) {
  const { pricing } = useSettingsStore();
  const inputTokens = Math.max(0, data.promptTokens - data.cacheReadTokens - data.cacheWriteTokens);
  const outputTokens = Math.max(0, data.tokenUsage - data.promptTokens);
  const cacheHitRate = calculateRate(data.cacheReadTokens, data.cacheReadTokens + inputTokens);
  const cacheReuseRate = calculateRate(
    data.cacheReadTokens,
    data.cacheReadTokens + data.cacheWriteTokens + inputTokens,
  );
  const successfulCallRate = calculateRate(data.successfulCalls, data.llmCalls);
  const costs = {
    input: priceTokens(inputTokens, pricing.input_per_million),
    output: priceTokens(outputTokens, pricing.output_per_million),
    cacheRead: priceTokens(data.cacheReadTokens, pricing.cache_read_per_million),
    cacheWrite: priceTokens(data.cacheWriteTokens, pricing.cache_write_per_million),
  };
  const totalCost = costs.input + costs.output + costs.cacheRead + costs.cacheWrite;

  const callsDetail = [
    t("总调用：{count}", { count: formatMetricValue(data.llmCalls) }),
    t("成功调用：{count}", { count: formatMetricValue(data.successfulCalls) }),
    t("异常调用：{count}", { count: formatMetricValue(data.failedCalls) }),
    t("成功占比：{rate}", { rate: formatRate(successfulCallRate) }),
  ].join("\n");
  const tokensDetail = [
    t("总请求：{tokens}", { tokens: formatMetricValue(data.tokenUsage) }),
    t("提示词：{tokens}", { tokens: formatMetricValue(data.promptTokens) }),
    t("输出推算：{tokens}", { tokens: formatMetricValue(outputTokens) }),
    t("非缓存输入：{tokens}", { tokens: formatMetricValue(inputTokens) }),
    t("缓存读取：{tokens}", { tokens: formatMetricValue(data.cacheReadTokens) }),
    t("缓存写入：{tokens}", { tokens: formatMetricValue(data.cacheWriteTokens) }),
  ].join("\n");
  const cacheDetail = [
    t("公式：缓存读取 /（缓存读取 + 非缓存输入）"),
    t("默认 {defaultRate} / 计入创建 {reuseRate}", {
      defaultRate: formatRate(cacheHitRate),
      reuseRate: formatRate(cacheReuseRate),
    }),
  ].join("\n");
  const costDetail = [
    t("普通输入：{tokens} × ${price}/1M = {cost}", {
      tokens: formatMetricValue(inputTokens),
      price: pricing.input_per_million,
      cost: formatUSD(costs.input),
    }),
    t("模型输出：{tokens} × ${price}/1M = {cost}", {
      tokens: formatMetricValue(outputTokens),
      price: pricing.output_per_million,
      cost: formatUSD(costs.output),
    }),
    t("缓存读取：{tokens} × ${price}/1M = {cost}", {
      tokens: formatMetricValue(data.cacheReadTokens),
      price: pricing.cache_read_per_million,
      cost: formatUSD(costs.cacheRead),
    }),
    t("缓存写入：{tokens} × ${price}/1M = {cost}", {
      tokens: formatMetricValue(data.cacheWriteTokens),
      price: pricing.cache_write_per_million,
      cost: formatUSD(costs.cacheWrite),
    }),
    t("合计：{cost}", { cost: formatUSD(totalCost) }),
  ].join("\n");

  return <Card as="section" className={styles.root} aria-label={t("调用统计")}>
    <Metric
      label={t("调用")}
      value={<>
        {formatCompactInteger(data.llmCalls)}
        {data.failedCalls > 0 && <span className={styles.failed}>{t("· {count} 失败", { count: formatCompactInteger(data.failedCalls) })}</span>}
      </>}
      detail={callsDetail}
    />
    <Metric label="Token" value={formatCompactInteger(data.tokenUsage)} detail={tokensDetail} />
    <Metric label={t("缓存命中")} value={cacheHitRate === null ? "—" : formatRate(cacheHitRate, 1)} detail={cacheDetail} />
    <Metric label={t("估算价值")} value={formatUSD(totalCost)} detail={costDetail} />
  </Card>;
}
