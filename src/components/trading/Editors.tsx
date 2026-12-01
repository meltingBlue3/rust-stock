import { invoke } from "@tauri-apps/api/core";
import { useEffect, useState, type FormEvent, type ReactNode } from "react";
import { instrumentCurrency, instrumentKey } from "../../quotes.ts";
import { beijingDateTime, effectivePrice, fillThresholds, legacyThresholdOverrides, numeric, planActions, planChannels, planStates,
  type Editor, type PlanAction, type PlanChannel, type PlanDetails, type PlanInput, type PlanState, type Scenario, type TradeInput } from "../../trading.ts";
import type { Instrument, Quote } from "../../types.ts";
import { Dialog, InstrumentPicker } from "./shared.tsx";

type Props = { draft: Editor; close: () => void; saved: (type: Editor["type"]) => void };

function FormDialog({ title, close, submit, busy, error, wide, children }: {
  title: string; close: () => void; submit: (event: FormEvent<HTMLFormElement>) => void;
  busy: boolean; error: string; wide?: boolean; children: ReactNode;
}) {
  return <Dialog title={title} close={close} busy={busy} wide={wide}>
    <form className="phase4e-dialog-form" onSubmit={submit}>
      <div className="phase4e-dialog-body">{error ? <p className="phase4e-message warn" role="alert">{error}</p> : null}{children}</div>
      <footer><button className="btn-secondary" type="button" disabled={busy} onClick={close}>取消</button>
        <button className="btn-primary" type="submit" disabled={busy}>{busy ? "保存中…" : "保存"}</button></footer>
    </form>
  </Dialog>;
}

const tradeNumbers = [
  ["price", "成交价", "any"], ["quantity", "成交数量（股）", "1"], ["fee", "手续费", "any"], ["stopLoss", "止损价", "any"], ["takeProfit", "止盈价", "any"],
] as const;

function TradeEditor({ draft, close, saved }: Omit<Props, "draft"> & { draft: Extract<Editor, { type: "trade" }> }) {
  const { record, seed } = draft;
  const [stock, setStock] = useState(record?.instrument ?? seed?.instrument);
  const [input, setInput] = useState<TradeInput>(() => record ?? {
    id: null, instrumentKey: "", direction: seed?.direction ?? "buy", price: seed?.price ?? 0, quantity: 0, fee: 0,
    tradingTime: beijingDateTime(), stopLoss: seed?.stopLoss ?? 0, takeProfit: seed?.takeProfit ?? 0, reason: seed?.reason ?? "", notes: "",
  });
  const [warning, setWarning] = useState<{ key: string; text: string }>();
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);
  const key = stock ? instrumentKey(stock) : "";
  const initialKey = record?.instrumentKey ?? (seed ? instrumentKey(seed.instrument) : "");
  useEffect(() => {
    if (!key || (key === initialKey && (record || seed?.price))) return;
    let current = true;
    void invoke<Quote>("quote_stock", { input: key }).then((quote) => {
      const price = effectivePrice(quote);
      if (current && price !== null) setInput((previous) => previous.price ? previous : { ...previous, price });
    }).catch(() => {});
    return () => { current = false; };
  }, [key, initialKey, record, seed?.price]);
  useEffect(() => {
    if (!key || record || input.direction !== "buy") return;
    let current = true;
    void invoke<string | null>("trading_frequency", { key }).then((message) => {
      if (current) setWarning({ key, text: message ?? "" });
    }).catch(() => {});
    return () => { current = false; };
  }, [key, record, input.direction]);

  async function submit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (busy) return;
    if (!key) { setError("请选择标的。"); return; }
    setError(""); setBusy(true);
    try {
      const time = input.tradingTime.length === 16 ? input.tradingTime + ":00" : input.tradingTime;
      await invoke("trading_save", { trade: { ...input, instrumentKey: key, tradingTime: time } });
      saved("trade");
    } catch (error) { setError(String(error)); }
    finally { setBusy(false); }
  }
  const currency = stock ? instrumentCurrency(stock) : "";
  return <FormDialog title={record ? "编辑交易记录" : "添加交易记录"} close={close} submit={(event) => void submit(event)} busy={busy} error={error}>
    {!record && input.direction === "buy" && warning?.key === key && warning?.text ? <p className="phase4e-message warn">{warning.text} 请确认本次交易符合计划。</p> : null}
    <div className="phase4e-form-grid three">
      <InstrumentPicker value={stock} onChange={(value) => {
        setStock(value);
        setInput((previous) => ({ ...previous, price: value && instrumentKey(value) === initialKey ? record?.price ?? seed?.price ?? 0 : 0 }));
      }} />
      <label>方向<select value={input.direction} onChange={(event) => setInput({ ...input, direction: event.target.value as TradeInput["direction"] })}>
        <option value="buy">买入</option><option value="sell">卖出</option></select></label>
      <label>交易时间（北京时间）<input required type="datetime-local" step="1" value={input.tradingTime} onChange={(event) => setInput({ ...input, tradingTime: event.target.value })} /></label>
      {tradeNumbers.map(([field, label, step]) => <label key={field}>{label}{field === "price" && currency ? " · " + currency : ""}
        <input type="number" step={step} min={field === "quantity" ? 1 : field === "price" ? 0.00000001 : 0}
          required={field === "price" || field === "quantity"} value={input[field] || ""}
          onChange={(event) => setInput({ ...input, [field]: Number(event.target.value) })} />
      </label>)}
      <div className="phase4e-form-metric"><small>成交金额 {currency}</small><strong>{numeric.format(input.price * input.quantity)}</strong></div>
      <label className="span-all">交易理由<textarea rows={2} value={input.reason} onChange={(event) => setInput({ ...input, reason: event.target.value })} /></label>
      <label className="span-all">心态 / 复盘 / 备注<textarea rows={2} value={input.notes} onChange={(event) => setInput({ ...input, notes: event.target.value })} /></label>
    </div>
  </FormDialog>;
}

const emptyScenario = (): Scenario => ({
  title: "", actionType: "buy", ideal: false, condition: "", action: "", position: "", buyRange: "", stopLossText: "",
  firstTargetText: "", secondTargetText: "", notes: "", triggerMin: 0, triggerMax: 0, stopLoss: 0,
  firstMin: 0, firstMax: 0, secondMin: 0, secondMax: 0, manualThresholds: [],
});
const scenarioTexts = [
  ["title", "情景标题"], ["condition", "触发条件"], ["action", "动作建议"], ["position", "仓位"],
  ["buyRange", "买入区间"], ["stopLossText", "止损价"], ["firstTargetText", "第一目标"], ["secondTargetText", "第二目标"], ["notes", "策略说明"],
] as const;
const thresholdFields = [
  ["triggerMin", "触发下限"], ["triggerMax", "触发上限"], ["stopLoss", "止损价"], ["firstMin", "目标1下限"],
  ["firstMax", "目标1上限"], ["secondMin", "目标2下限"], ["secondMax", "目标2上限"],
] as const;
type DraftScenario = Scenario & { formKey: number };
type DraftDiscipline = PlanDetails["disciplines"][number] & { formKey: number };

function PlanEditor({ draft, close, saved }: Omit<Props, "draft"> & { draft: Extract<Editor, { type: "plan" }> }) {
  const { plan } = draft;
  const [stock, setStock] = useState<Instrument | undefined>(plan?.instrument ?? draft.instrument);
  const [startDate, setStartDate] = useState(plan?.startDate ?? beijingDateTime().slice(0, 10));
  const [endDate, setEndDate] = useState(plan?.endDate ?? "");
  const [status, setStatus] = useState<PlanState>(plan?.status ?? "pending");
  const [enableAlert, setEnableAlert] = useState(plan?.enableAlert ?? false);
  const [fields, setFields] = useState(() => ({
    assessment: plan?.details.assessment ?? "", channels: plan?.details.channels ?? [],
    summary: plan?.details.summary ?? "", risk: plan?.details.risk ?? "", notes: plan?.details.notes ?? "",
  }));
  const [scenarios, setScenarios] = useState<DraftScenario[]>(() =>
    (plan?.details.scenarios ?? [emptyScenario()]).map((scenario, formKey) => ({
      ...scenario, formKey, manualThresholds: scenario.manualThresholds ?? legacyThresholdOverrides(scenario),
    })));
  const [disciplines, setDisciplines] = useState<DraftDiscipline[]>(() => (plan?.details.disciplines ?? [{ principle: "", description: "" }]).map((rule, formKey) => ({ ...rule, formKey })));
  const [nextKey, setNextKey] = useState(scenarios.length + disciplines.length);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  function patchScenario(key: number, patch: Partial<Scenario>) {
    setScenarios((previous) => previous.map((scenario) => scenario.formKey === key ? { ...scenario, ...patch } : scenario));
  }
  function fillScenario(key: number) {
    setScenarios((previous) => previous.map((scenario) => scenario.formKey === key ? { ...fillThresholds(scenario), formKey: key } : scenario));
  }
  async function submit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (busy) return;
    if (!stock) { setError("请选择标的。"); return; }
    setBusy(true); setError("");
    try {
      const input: PlanInput = { id: plan?.id ?? null, revision: plan?.revision, instrumentKey: instrumentKey(stock), startDate, endDate: endDate || null, status,
        enableAlert, details: { ...fields, scenarios: scenarios.map(({ formKey: _key, ...scenario }) => fillThresholds(scenario)),
          disciplines: disciplines.map(({ formKey: _key, ...item }) => item) } };
      await invoke("operation_plan_save", { plan: input });
      saved("plan");
    } catch (error) { setError(String(error)); }
    finally { setBusy(false); }
  }
  return <FormDialog title={plan ? "编辑操作计划" : "新增操作计划"} close={close} wide submit={(event) => void submit(event)} busy={busy} error={error}>
    <div className="phase4e-form-grid three">
      <InstrumentPicker value={stock} onChange={setStock} />
      <label>计划日期<input type="date" required value={startDate} onChange={(event) => setStartDate(event.target.value)} /></label>
      <label>结束日期（选填）<input type="date" min={startDate} value={endDate} onChange={(event) => setEndDate(event.target.value)} /></label>
      <label>状态<select value={status} onChange={(event) => setStatus(event.target.value as PlanState)}>
        {Object.entries(planStates).map(([key, name]) => <option key={key} value={key}>{name}</option>)}
      </select></label>
      <fieldset className="span-two"><legend>盘中预警</legend>
        <label className="inline"><input type="checkbox" checked={enableAlert} onChange={(event) => setEnableAlert(event.target.checked)} /> 启用</label>
        {Object.entries(planChannels).map(([key, name]) => {
          const channel = key as PlanChannel;
          return <label key={key} className="inline"><input type="checkbox" checked={fields.channels.includes(channel)} onChange={(event) => {
            const checked = event.target.checked;
            setFields((old) => ({ ...old, channels: checked ? [...old.channels, channel] : old.channels.filter((v) => v !== channel) }));
          }} /> {name}</label>;
        })}<small>留空使用全部已配置渠道</small>
      </fieldset>
      <label className="span-all">总体判断<textarea rows={2} value={fields.assessment} onChange={(event) => setFields({ ...fields, assessment: event.target.value })} /></label>
    </div>
    <div className="phase4e-section-head"><h3>情景操作方案</h3><button className="btn-secondary" type="button" onClick={() => {
      setScenarios([...scenarios, { ...emptyScenario(), formKey: nextKey }]); setNextKey(nextKey + 1);
    }}>+ 添加情景</button></div>
    {scenarios.map((s, index) => <section className="phase4e-form-group" key={s.formKey}>
      <div className="phase4e-section-head"><strong>情景 {index + 1}</strong>
        <label className="inline"><input type="checkbox" checked={s.ideal} onChange={(event) => patchScenario(s.formKey, { ideal: event.target.checked })} /> 最理想</label>
        <button type="button" className="phase4e-link danger" disabled={scenarios.length === 1} onClick={() => setScenarios(scenarios.filter((v) => v.formKey !== s.formKey))}>移除情景</button>
      </div>
      <div className="phase4e-form-grid three">
        <label>动作类型<select value={s.actionType} onChange={(event) => patchScenario(s.formKey, { actionType: event.target.value as PlanAction })}>
          {Object.entries(planActions).map(([key, name]) => <option key={key} value={key}>{name}</option>)}</select></label>
        {scenarioTexts.map(([field, label]) => <label key={field} className={field === "notes" ? "span-all" : ""}>{label}
          <input value={s[field]} onChange={(event) => patchScenario(s.formKey, { [field]: event.target.value })}
            onBlur={["condition", "buyRange", "stopLossText", "firstTargetText", "secondTargetText"].includes(field) ? () => fillScenario(s.formKey) : undefined} />
        </label>)}
      </div>
      <details className="phase4e-thresholds"><summary>量化监控条件</summary>
        <div className="phase4e-form-grid three">{thresholdFields.map(([field, label]) => <label key={field}>{label}
          <input type="number" min="0" step="any" value={s[field] || (s.manualThresholds?.includes(field) ? 0 : "")}
            onChange={(event) => {
              const raw = event.target.value;
              const overrides = (s.manualThresholds ?? []).filter((key) => key !== field);
              if (raw !== "") overrides.push(field);
              patchScenario(s.formKey, { [field]: Number(raw), manualThresholds: overrides });
            }} />
        </label>)}</div>
      </details>
    </section>)}
    <div className="phase4e-section-head"><h3>操作纪律</h3><button type="button" className="btn-secondary" onClick={() => {
      setDisciplines([...disciplines, { principle: "", description: "", formKey: nextKey }]); setNextKey(nextKey + 1);
    }}>+ 添加纪律</button></div>
    {disciplines.map((rule) => <div className="phase4e-discipline" key={rule.formKey}>
      <label>原则<input value={rule.principle} onChange={(event) => setDisciplines(disciplines.map((v) => v.formKey === rule.formKey ? { ...v, principle: event.target.value } : v))} /></label>
      <label>说明<input value={rule.description} onChange={(event) => setDisciplines(disciplines.map((v) => v.formKey === rule.formKey ? { ...v, description: event.target.value } : v))} /></label>
      <button type="button" className="phase4e-link danger" disabled={disciplines.length === 1} onClick={() => setDisciplines(disciplines.filter((v) => v.formKey !== rule.formKey))}>移除</button>
    </div>)}
    <div className="phase4e-form-grid three">
      {([["summary", "一句话总结"], ["risk", "风险提示"], ["notes", "备注"]] as const).map(([field, label]) => <label key={field}>{label}
        <textarea rows={2} value={fields[field]} onChange={(event) => setFields({ ...fields, [field]: event.target.value })} />
      </label>)}
    </div>
  </FormDialog>;
}

export default function Editors(props: Props) {
  return props.draft.type === "trade" ? <TradeEditor draft={props.draft} close={props.close} saved={props.saved} />
    : <PlanEditor draft={props.draft} close={props.close} saved={props.saved} />;
}
