import { useEffect, useRef, useState } from "react";

import { formatPrice } from "../kline.ts";
import {
  alertPriceDecimals,
  currencyPrefix,
  currencyUnitLabel,
  formatAlertRuleLabel,
  formatAlertRuleThreshold,
  instrumentCurrency,
  instrumentDisplayCode,
  instrumentKey,
  instrumentPriceDecimals,
} from "../quotes.ts";
import type { AlertRuleType, Instrument, PriceAlert, Quote } from "../types.ts";

export type CreateAlertPayload = {
  input: string;
  ruleType: AlertRuleType;
  threshold: number;
  cooldownSeconds: number;
  oncePerDay: boolean;
};

export type AlertModalProps = {
  open: boolean;
  instrument: Instrument;
  quote: Quote | null;
  alerts: PriceAlert[];
  allowAfterHoursAlerts: boolean;
  busy: boolean;
  error: string;
  notice: string;
  onClose: () => void;
  onCreate: (payload: CreateAlertPayload) => Promise<void>;
  onToggle: (id: number, enabled: boolean) => Promise<void>;
  onDelete: (id: number) => Promise<void>;
  onSetAfterHours: (enabled: boolean) => Promise<void>;
  onSendTestNotification: (instrumentInput: string) => Promise<void>;
  onSelectInstrument: (instrumentInput: string) => void;
};

function defaultThresholdFor(
  ruleType: AlertRuleType,
  quote: Quote | null,
  decimals: number,
): string {
  if (ruleType === "change_pct_up" || ruleType === "change_pct_down") {
    return "3.00";
  }
  const refPrice =
    quote && quote.price > 0 ? quote.price : (quote?.previousClose ?? 20);
  const factor = ruleType === "price_above" ? 1.02 : 0.98;
  const minStep = decimals === 3 ? 0.001 : 0.01;
  return Math.max(minStep, refPrice * factor).toFixed(decimals);
}

function tradingHoursHint(instrument: Instrument): string {
  const m = instrument.market.toUpperCase();
  if (m === "HK") {
    return "港股交易时段（09:00–12:00、13:00–16:10 香港时间，午休 12:00–13:00 拦截）";
  }
  if (m === "US") {
    return "美股交易时段（美东 04:00–20:00 含盘前/盘中/盘后，自动识别 EST/EDT 夏令时）";
  }
  return "A 股 / 北交所交易时段（09:15–11:30、13:00–15:00 北京时间，午休 11:30–13:00 拦截）";
}

export function AlertModal({
  open,
  instrument,
  quote,
  alerts,
  allowAfterHoursAlerts,
  busy,
  error,
  notice,
  onClose,
  onCreate,
  onToggle,
  onDelete,
  onSetAfterHours,
  onSendTestNotification,
  onSelectInstrument,
}: AlertModalProps) {
  const tsCode = instrumentDisplayCode(instrument);
  const activeKey = instrumentKey(instrument);
  const currency = instrumentCurrency(quote ?? instrument);
  const unitLabel = currencyUnitLabel(currency);
  const prefix = currencyPrefix(currency);
  const decimals = instrumentPriceDecimals(instrument, quote);

  const [ruleType, setRuleType] = useState<AlertRuleType>("price_above");
  const [thresholdText, setThresholdText] = useState(() =>
    defaultThresholdFor("price_above", quote, decimals),
  );
  const [dedupMode, setDedupMode] = useState<"cooldown" | "once">("cooldown");
  const [listScope, setListScope] = useState<"current" | "all">("current");
  const [localError, setLocalError] = useState("");

  const quoteRef = useRef(quote);
  quoteRef.current = quote;
  const decimalsRef = useRef(decimals);
  decimalsRef.current = decimals;

  // Initialize draft only when the modal opens or switches to a different instrument,
  // so 5-second background quote pushes never overwrite the user's in-progress draft.
  useEffect(() => {
    if (!open) return;
    setRuleType("price_above");
    setThresholdText(
      defaultThresholdFor("price_above", quoteRef.current, decimalsRef.current),
    );
    setDedupMode("cooldown");
    setLocalError("");
  }, [open, activeKey]);

  if (!open) return null;

  const isPercentRule =
    ruleType === "change_pct_up" || ruleType === "change_pct_down";
  const currentAlerts = alerts.filter(
    (item) => instrumentKey(item) === activeKey,
  );
  const visibleAlerts = listScope === "current" ? currentAlerts : alerts;

  async function handleSubmit(event: React.FormEvent) {
    event.preventDefault();
    setLocalError("");
    const parsed = Number(thresholdText.trim());
    if (!Number.isFinite(parsed) || parsed <= 0) {
      setLocalError(
        isPercentRule
          ? "请输入大于 0 的涨跌幅百分比阈值（例如 3.00）。"
          : `请输入大于 0 的目标价（${unitLabel}）。`,
      );
      return;
    }
    const precision = isPercentRule ? 2 : decimals;
    await onCreate({
      input: activeKey,
      ruleType,
      threshold: Number(parsed.toFixed(precision)),
      cooldownSeconds: 300,
      oncePerDay: dedupMode === "once",
    });
  }

  return (
    <div
      className="modal-scrim open"
      role="dialog"
      aria-modal="true"
      aria-labelledby="alert-modal-title"
      onMouseDown={(event) => {
        if (event.target === event.currentTarget) {
          onClose();
        }
      }}
    >
      <div className="modal-card alert-modal-card">
        <div className="modal-head">
          <span id="alert-modal-title">
            价位预警 · {quote?.name ?? instrument.name} ({tsCode})
          </span>
          <button
            type="button"
            className="modal-close-btn"
            aria-label="关闭预警面板"
            onClick={onClose}
          >
            ×
          </button>
        </div>

        <form className="modal-body" onSubmit={(e) => void handleSubmit(e)}>
          <div className="alert-form-grid">
            <div className="field-row">
              <label htmlFor="alert-rule-type">触发条件</label>
              <select
                id="alert-rule-type"
                value={ruleType}
                disabled={busy}
                onChange={(event) => {
                  const next = event.currentTarget.value as AlertRuleType;
                  setRuleType(next);
                  setThresholdText(defaultThresholdFor(next, quote, decimals));
                }}
              >
                <option value="price_above">股价涨破目标价（现价 ≥ 阈值）</option>
                <option value="price_below">股价跌破目标价（现价 ≤ 阈值）</option>
                <option value="change_pct_up">日涨幅达到阈值（涨幅 ≥ %）</option>
                <option value="change_pct_down">日跌幅达到阈值（跌幅 ≥ %）</option>
              </select>
            </div>

            <div className="field-row">
              <label htmlFor="alert-threshold">
                {isPercentRule ? "涨跌幅阈值（%）" : `目标价（${unitLabel}）`}
              </label>
              <input
                id="alert-threshold"
                className="mono"
                type="number"
                step={isPercentRule ? "0.01" : decimals === 3 ? "0.001" : "0.01"}
                min={isPercentRule ? "0.01" : decimals === 3 ? "0.001" : "0.01"}
                value={thresholdText}
                disabled={busy}
                onChange={(event) => setThresholdText(event.currentTarget.value)}
              />
            </div>

            <div className="field-row">
              <label htmlFor="alert-dedup">去重冷却策略</label>
              <select
                id="alert-dedup"
                value={dedupMode}
                disabled={busy}
                onChange={(event) =>
                  setDedupMode(event.currentTarget.value as "cooldown" | "once")
                }
              >
                <option value="cooldown">5 分钟冷却去重（300 秒）</option>
                <option value="once">当日仅提醒一次（跨交易日恢复）</option>
              </select>
            </div>
          </div>

          <p className="field-hint">
            当前最新价{" "}
            <strong className="mono">
              {prefix}
              {formatPrice(quote?.price, decimals)}
            </strong>
            {!prefix ? ` ${unitLabel}` : ""}
            {quote?.changePercent !== null && quote?.changePercent !== undefined
              ? `（涨跌幅 ${quote.changePercent > 0 ? "+" : ""}${quote.changePercent.toFixed(2)}%）`
              : ""}
            。预警默认在{tradingHoursHint(instrument)}每 5 秒后台评估并推送 Windows 系统通知。
          </p>

          {localError || error ? (
            <div className="modal-inline-error" role="alert">
              {localError || error}
            </div>
          ) : null}

          {notice ? (
            <div className="modal-inline-notice" role="status">
              {notice}
            </div>
          ) : null}

          <div className="alert-form-submit-row">
            <button type="submit" className="btn-primary" disabled={busy}>
              {busy ? "保存中…" : "+ 保存并启用监控"}
            </button>
          </div>
        </form>

        <div className="alert-list-section">
          <div className="alert-list-head">
            <div className="alert-scope-tabs" role="tablist">
              <button
                type="button"
                role="tab"
                aria-selected={listScope === "current"}
                className={listScope === "current" ? "active" : ""}
                onClick={() => setListScope("current")}
              >
                当前标的（{currentAlerts.length}）
              </button>
              <button
                type="button"
                role="tab"
                aria-selected={listScope === "all"}
                className={listScope === "all" ? "active" : ""}
                onClick={() => setListScope("all")}
              >
                全部预警（{alerts.length}）
              </button>
            </div>
          </div>

          {visibleAlerts.length > 0 ? (
            <div className="alert-rules-list" role="list">
              {visibleAlerts.map((rule) => {
                const ruleCurrency = instrumentCurrency(rule);
                const ruleDecimals = alertPriceDecimals(rule, rule.threshold);
                return (
                  <div
                    key={rule.id}
                    className={`alert-rule-item ${rule.enabled ? "" : "paused"}`}
                    role="listitem"
                  >
                    <div className="alert-rule-main">
                      <div className="alert-rule-title">
                        {listScope === "all" ? (
                          <button
                            type="button"
                            className="alert-stock-link"
                            onClick={() => {
                              onSelectInstrument(instrumentKey(rule));
                              onClose();
                            }}
                          >
                            {rule.name}{" "}
                            <span className="mono">{rule.tsCode}</span>
                          </button>
                        ) : null}
                        <span className="alert-rule-badge mono">
                          {formatAlertRuleThreshold(
                            rule.ruleType,
                            rule.threshold,
                            ruleCurrency,
                            ruleDecimals,
                          )}
                        </span>
                        <span className="alert-rule-kind">
                          {formatAlertRuleLabel(rule.ruleType)}
                        </span>
                      </div>
                      <div className="alert-rule-meta">
                        <span>
                          {rule.oncePerDay
                            ? "当日仅一次"
                            : `冷却 ${rule.cooldownSeconds} 秒`}
                        </span>
                        {rule.lastTriggeredDate ? (
                          <span className="mono">
                            · 最近触发 {rule.lastTriggeredDate}
                          </span>
                        ) : (
                          <span>· 未触发</span>
                        )}
                      </div>
                    </div>
                    <div className="alert-rule-actions">
                      <button
                        type="button"
                        className={`rule-toggle-btn ${rule.enabled ? "on" : "off"}`}
                        disabled={busy}
                        onClick={() => void onToggle(rule.id, !rule.enabled)}
                      >
                        {rule.enabled ? "监控中" : "已暂停"}
                      </button>
                      <button
                        type="button"
                        className="rule-delete-btn"
                        disabled={busy}
                        title="删除预警"
                        aria-label={`删除 ${rule.name} 预警`}
                        onClick={() => void onDelete(rule.id)}
                      >
                        删除
                      </button>
                    </div>
                  </div>
                );
              })}
            </div>
          ) : (
            <div className="alert-rules-empty">
              {listScope === "current"
                ? `暂无 ${tsCode} 的价位预警，可在上方添加。`
                : "尚未创建任何价位预警。"}
            </div>
          )}
        </div>

        <div className="modal-foot alert-modal-foot">
          <label className="after-hours-toggle">
            <input
              type="checkbox"
              checked={allowAfterHoursAlerts}
              disabled={busy}
              onChange={(event) =>
                void onSetAfterHours(event.currentTarget.checked)
              }
            />
            <span>盘外验证模式（非交易时段也评估预警）</span>
          </label>
          <div className="alert-foot-actions">
            <button
              type="button"
              className="btn-secondary"
              disabled={busy}
              title="向当前系统发送一条当前标的的原生桌面通知，用于验收通知与回跳链路"
              onClick={() => void onSendTestNotification(activeKey)}
            >
              发送测试通知
            </button>
            <button type="button" className="btn-secondary" onClick={onClose}>
              完成
            </button>
          </div>
        </div>
      </div>
    </div>
  );
}
