import { drawingGroups, drawingTools, formatCst, studyGroups, type SignalSettings, type Tool } from "../chartStudies.ts";
import { formatPeriodLabel, formatPrice } from "../kline.ts";
import type { PeriodCode } from "../types.ts";
import type { useChartStudies } from "./useChartStudies.ts";

type Controls = ReturnType<typeof useChartStudies>;

export function ChartStudyToolbar({ controls, settings, decimals, onSettings, canDraw }: {
  controls: Controls; settings?: SignalSettings; decimals: number; canDraw: boolean;
  onSettings?: (settings: SignalSettings) => void;
}) {
  const { prefs, tool, setToolMode, savedOpen, setSavedOpen, drawings, canUndo, undo, remove, busy } = controls;
  return <div className="chart-analysis-toolbar">
    <button type="button" aria-pressed={!prefs.collapsed} onClick={controls.toggleCollapsed}>◧ 指标栏 ({prefs.studies.length})</button>
    <div className="phase4c-toolgroup" role="group" aria-label="画线工具">
      {(["cursor", "measure", "impulse5", "predict3"] as const).map((key) =>
        <button type="button" key={key} aria-pressed={tool === key} onClick={() => setToolMode(key)} disabled={key !== "cursor" && !canDraw}
          title={key === "measure" ? "测量框内红绿成交量按 K 线方向估算" : undefined}>{drawingTools[key][0]}</button>
      )}
      <select aria-label="专业绘图" value={drawingGroups.some((group) => group.tools.includes(tool)) ? tool : ""} disabled={!canDraw}
        onChange={(event) => setToolMode(event.target.value ? event.target.value as Tool : "cursor")}>
        <option value="">专业绘图（13 种）</option>
        {drawingGroups.map((group) => <optgroup key={group.label} label={group.label}>
          {group.tools.map((key) => <option key={key} value={key}>{drawingTools[key][0]}</option>)}
        </optgroup>)}
      </select>
    </div>
    <div className="phase4c-toolgroup chart-analysis-actions">
      <button type="button" disabled={busy || !canUndo} onClick={undo}>↶ 撤销</button>
      <button type="button" aria-expanded={savedOpen} onClick={() => setSavedOpen(!savedOpen)}>已存画线 ({drawings.length})</button>
      <button type="button" disabled={!settings} aria-pressed={settings?.chartSound ?? false} onClick={() => settings && onSettings?.({ ...settings, chartSound: !settings.chartSound })}>图表音</button>
    </div>
    {savedOpen ? <div className="saved-drawings">
      <header><strong>本标的已存画线</strong><button type="button" onClick={() => setSavedOpen(false)} aria-label="关闭画线列表">×</button></header>
      {drawings.length ? <ul>{drawings.map((item) => <li key={item.id}>
        <div><strong>{drawingTools[item.tool][0]} · {formatPeriodLabel(item.period)}</strong>
          <small>{formatCst(item.savedAt)} 保存</small>
          <small>{item.anchors.map((anchor) => `${anchor.time} @ ${formatPrice(anchor.price, decimals)}`).join(" · ")}</small>
        </div>
        <button type="button" disabled={busy} onClick={() => void remove(item.id)}>删除</button>
      </li>)}</ul> : <p>选择画线工具，在 K 线上点击锚点。Esc 取消，Ctrl+Z 撤销。</p>}
      {drawings.length ? <footer><button type="button" disabled={busy} onClick={() => {
        if (window.confirm("清空本标的所有周期的画线？")) void remove();
      }}>清空本股</button></footer> : null}
    </div> : null}
  </div>;
}

export function ChartStudySidebar({ controls, period, settings, onSettings }: {
  controls: Controls; period: PeriodCode; settings?: SignalSettings; onSettings?: (settings: SignalSettings) => void;
}) {
  if (controls.prefs.collapsed) return <aside className="chart-studies collapsed">
    <button type="button" onClick={controls.toggleCollapsed} aria-label="展开技术指标栏">◧ 指标</button>
  </aside>;
  return <aside className="chart-studies" aria-label="技术指标">
    <header>技术指标<button type="button" onClick={controls.toggleCollapsed} aria-label="折叠技术指标栏">‹</button></header>
    {studyGroups.map((group) => <section key={group.label}>
      <h3>{group.label}</h3>
      <div className="chart-study-buttons">{group.items.map(([key, label, tip]) =>
        <button type="button" key={key} title={tip} aria-pressed={controls.studies.includes(key)} onClick={() => controls.toggleStudy(key)}>{label}</button>
      )}</div>
    </section>)}
    <section className="chart-study-settings">
      <label>买卖点灵敏度 <select disabled={!settings} value={settings?.rules.sensitivity ?? 6} onChange={(event) => settings && onSettings?.({
        ...settings, rules: { ...settings.rules, sensitivity: Number(event.target.value) as 4 | 6 | 7 },
      })}>
        <option value={4}>灵敏 {period === "101" ? "5/19" : "4/15"}</option>
        <option value={6}>标准 {period === "101" ? "8/19" : "6/15"}</option>
        <option value={7}>严格 {period === "101" ? "9/19" : "7/15"}</option>
      </select></label>
      <label>自动背离检测源 <select value={controls.prefs.divergence} onChange={(event) => controls.setDivergence(event.target.value)}>
        <option value="rsi">RSI</option><option value="macd">MACD</option><option value="kdj">KDJ</option>
      </select></label>
    </section>
  </aside>;
}
