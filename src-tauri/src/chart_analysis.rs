use std::collections::{BTreeMap, VecDeque};

use serde::{Deserialize, Serialize};

use crate::{
    chart_indicators::{Indicators, NA, candle_pattern, delta, sma},
    kline::{KlinePeriod, MAX_DEEP_BARS},
    tdx_mac::DailyBar,
};

pub(crate) const ROUTES: [&str; 15] = [
    "rsiCross",
    "kdjCross",
    "cciCross",
    "macdCross",
    "temaSlope",
    "trixSlope",
    "adxSlope",
    "vwapCross",
    "volSpike",
    "mfiCross",
    "cmfZero",
    "donBreak",
    "stFlip",
    "bbiCross",
    "smiZone",
];
const GROUPS: [usize; 19] = [0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 4, 0, 0, 2, 3];

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default, rename_all = "camelCase")]
pub(crate) struct SignalRules {
    pub sensitivity: u8,
    pub mode: SignalMode,
    pub routes: Vec<String>,
}

impl Default for SignalRules {
    fn default() -> Self {
        Self {
            sensitivity: 6,
            mode: SignalMode::Score,
            routes: vec![],
        }
    }
}

impl SignalRules {
    pub fn normalize(&mut self) -> Result<(), String> {
        if !matches!(self.sensitivity, 4 | 6 | 7)
            || self.routes.iter().any(|r| !ROUTES.contains(&r.as_str()))
        {
            return Err("信号灵敏度或指标路由无效。".into());
        }
        self.routes.sort_unstable();
        self.routes.dedup();
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum SignalMode {
    #[default]
    Score,
    Any,
    All,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Deserialize, Serialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum SignalKind {
    Buy,
    Sell,
    TemaBuy,
    TemaSell,
}

impl SignalKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Buy => "买点",
            Self::Sell => "卖点",
            Self::TemaBuy => "T确买",
            Self::TemaSell => "T确卖",
        }
    }
    pub fn code(self) -> &'static str {
        match self {
            Self::Buy => "buy",
            Self::Sell => "sell",
            Self::TemaBuy => "tema-buy",
            Self::TemaSell => "tema-sell",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ChartSignal {
    pub time: String,
    pub kind: SignalKind,
    pub score: usize,
    pub maximum: usize,
    pub reasons: Vec<String>,
    pub price: f64,
    pub marker_price: f64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Annotation {
    index: usize,
    study: &'static str,
    label: &'static str,
    bullish: bool,
    state: &'static str,
    from: Option<usize>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ChartAnalysis {
    pub signals: Vec<ChartSignal>,
    lines: BTreeMap<&'static str, Vec<Option<f64>>>,
    annotations: Vec<Annotation>,
    smi_zone: Vec<i8>,
    mass_zone: Vec<bool>,
}

fn crossed(values: &[f64], i: usize, level: f64, buy: bool) -> bool {
    let sign = if buy { 1.0 } else { -1.0 };
    (values[i] - level) * sign > 0.0 && (values[i - 1] - level) * sign <= 0.0
}

fn cross_series(a: &[f64], b: &[f64], i: usize, sign: f64) -> bool {
    (a[i] - b[i]) * sign > 0.0 && (a[i - 1] - b[i - 1]) * sign <= 0.0
}

fn hits(
    ind: &Indicators,
    i: usize,
    buy: bool,
    intraday: bool,
    patterns: &[Option<(bool, &'static str)>],
    extended: bool,
) -> [Option<&'static str>; 19] {
    let sign = if buy { 1.0 } else { -1.0 };
    let choose = |up, down| if buy { up } else { down };
    let kd_level = choose(35.0, 65.0);
    let don = if buy { &ind.don_high } else { &ind.don_low };
    [
        crossed(&ind.rsi, i, choose(30.0, 70.0), buy).then_some(if buy {
            "RSI上穿30"
        } else {
            "RSI下穿70"
        }),
        (cross_series(&ind.k, &ind.d, i, sign) && sign * (ind.k[i] - kd_level) < 0.0).then_some(
            if buy {
                "KDJ低位金叉"
            } else {
                "KDJ高位死叉"
            },
        ),
        crossed(&ind.cci, i, choose(-100.0, 100.0), buy).then_some(if buy {
            "CCI回穿-100"
        } else {
            "CCI回穿+100"
        }),
        cross_series(&ind.dif, &ind.dea, i, sign).then_some(match (buy, ind.dif[i] * sign < 0.0) {
            (true, true) => "MACD零轴下金叉",
            (true, false) => "MACD金叉",
            (false, true) => "MACD零轴上死叉",
            (false, false) => "MACD死叉",
        }),
        crossed(&ind.tema_speed, i, 0.0, buy).then_some(if buy {
            "TEMA斜率转正"
        } else {
            "TEMA斜率转负"
        }),
        crossed(&ind.trix_slope, i, 0.0, buy).then_some(if buy {
            "TRIX斜率转正"
        } else {
            "TRIX斜率转负"
        }),
        ((ind.adx[i] - ind.adx[i - 1]) * sign > 0.0
            && (ind.di_plus[i] - ind.di_minus[i]) * sign > 0.0)
            .then_some(if buy {
                "ADX转强(DI+>DI-)"
            } else {
                "ADX转弱(DI+<DI-)"
            }),
        cross_series(&ind.close, &ind.vwap, i, sign).then_some(match (intraday, buy) {
            (true, true) => "收复均价线",
            (true, false) => "跌破均价线",
            (false, true) => "收复VWAP",
            (false, false) => "跌破VWAP",
        }),
        (ind.volume_ma[i] > 0.0 && ind.volume[i] > 1.5 * ind.volume_ma[i]).then_some("放量"),
        crossed(&ind.mfi, i, choose(20.0, 80.0), buy).then_some(if buy {
            "MFI上穿20"
        } else {
            "MFI下穿80"
        }),
        crossed(&ind.cmf, i, 0.0, buy).then_some(if buy { "CMF转正" } else { "CMF转负" }),
        (i >= 2
            && (ind.close[i] - don[i - 1]) * sign > 0.0
            && (ind.close[i - 1] - don[i - 2]) * sign <= 0.0)
            .then_some(if buy {
                "突破20期高"
            } else {
                "跌破20期低"
            }),
        (ind.trend_dir[i] == sign as i8 && ind.trend_dir[i - 1] == -sign as i8).then_some(if buy {
            "趋势翻多"
        } else {
            "趋势翻空"
        }),
        cross_series(&ind.close, &ind.bbi, i, sign).then_some(if buy {
            "上穿BBI"
        } else {
            "下穿BBI"
        }),
        (ind.smi_turn[i] == sign as i8).then_some(if buy {
            "SMI底部区转强"
        } else {
            "SMI顶部区转弱"
        }),
        (extended && crossed(&ind.bias, i, choose(-8.0, 8.0), buy)).then_some(if buy {
            "BIAS超卖回升"
        } else {
            "BIAS超买回落"
        }),
        patterns[i]
            .filter(|(bullish, _)| extended && *bullish == buy)
            .map(|(_, label)| label),
        (extended && crossed(&ind.profit, i, choose(0.10, 0.90), buy)).then_some(if buy {
            "获利盘回升(超跌)"
        } else {
            "获利盘回落(抛压)"
        }),
        (extended && crossed(&ind.mtf, i, choose(60.0, 40.0), buy)).then_some(if buy {
            "多周期共振转多"
        } else {
            "多周期共振转空"
        }),
    ]
}

fn new_signal(
    bar: &DailyBar,
    kind: SignalKind,
    buy: bool,
    maximum: usize,
    reasons: Vec<String>,
) -> ChartSignal {
    ChartSignal {
        time: bar.trading_date.clone(),
        kind,
        score: reasons.len(),
        maximum,
        reasons,
        price: bar.close,
        marker_price: if buy { bar.low } else { bar.high },
    }
}

fn extended_resonance(period: KlinePeriod) -> bool {
    matches!(period, KlinePeriod::Day | KlinePeriod::Week)
}

fn resonance(
    bars: &[DailyBar],
    ind: &Indicators,
    period: KlinePeriod,
    rules: &SignalRules,
    patterns: &[Option<(bool, &'static str)>],
) -> Vec<ChartSignal> {
    if bars.len() < 30 {
        return vec![];
    }
    let intraday = period.is_minute();
    let extended = extended_resonance(period);
    let maximum = if extended { 19 } else { 15 };
    let score_threshold = if extended {
        (f64::from(rules.sensitivity) * 19.0 / 15.0).round() as usize
    } else {
        rules.sensitivity as usize
    };
    let selected: [bool; 15] =
        ROUTES.map(|route| rules.routes.is_empty() || rules.routes.iter().any(|r| r == route));
    let ma250 = sma(&ind.close, 250);
    let atr250 = sma(&ind.atr, 250);
    let mut signals = vec![];
    for buy in [true, false] {
        let kind = if buy {
            SignalKind::Buy
        } else {
            SignalKind::Sell
        };
        let window_size = if buy { 4 } else { 2 };
        let mut recent = VecDeque::with_capacity(window_size + 1);
        let mut last_candidate = None;
        for i in 1..bars.len() {
            recent.push_back(hits(ind, i, buy, intraday, patterns, extended));
            if recent.len() > window_size {
                recent.pop_front();
            }
            if i < 4 {
                continue;
            }
            let close = ind.close[i];
            if !intraday {
                let calm = i == 0 || atr250[i - 1].is_nan() || ind.atr[i] / atr250[i - 1] < 1.3;
                let chop = ind.chop[i];
                let rsi = ind.rsi[i];
                let ma20 = ind.ma20[i];
                let permitted = if buy {
                    let m60 = i.checked_sub(60).map_or(NA, |j| close / ind.close[j] - 1.0);
                    let dma = close / ma250[i] - 1.0;
                    (ma20.is_nan() || close > ma20)
                        && (chop.is_nan() || chop < 45.0)
                        && ((calm
                            && (m60.is_nan() || m60 <= 0.15)
                            && (rsi.is_nan() || rsi >= 50.0)
                            && (dma.is_nan() || dma >= 0.0))
                            || dma <= -0.05)
                } else {
                    (ma20.is_nan() || close < ma20)
                        && calm
                        && !(38.2..=61.8).contains(&chop)
                        && close < ind.close[i - 1]
                        && (rsi.is_nan() || rsi <= 50.0)
                };
                if !permitted {
                    continue;
                }
            }
            let mut routes = [false; 19];
            let mut groups = [false; 5];
            let mut reasons = Vec::with_capacity(maximum);
            for row in &recent {
                for (j, label) in row.iter().enumerate().take(maximum) {
                    if let Some(label) = label
                        && (j < ROUTES.len() && selected[j]
                            || j >= ROUTES.len() && rules.mode == SignalMode::Score)
                        && !routes[j]
                    {
                        routes[j] = true;
                        groups[GROUPS[j]] = true;
                        reasons.push((*label).to_string());
                    }
                }
            }
            let passed = match rules.mode {
                SignalMode::Score => {
                    reasons.len() >= score_threshold
                        && groups.into_iter().filter(|x| *x).count() >= 2
                }
                SignalMode::Any => !reasons.is_empty(),
                SignalMode::All => selected
                    .iter()
                    .enumerate()
                    .all(|(j, enabled)| !enabled || routes[j]),
            };
            if passed {
                if last_candidate.is_none_or(|last| i - last > 5) {
                    signals.push(new_signal(&bars[i], kind, buy, maximum, reasons));
                }
                last_candidate = Some(i);
            }
        }
    }
    signals.sort_by(|a, b| a.time.cmp(&b.time));
    let mut resolved = Vec::with_capacity(signals.len());
    let mut rows = signals.into_iter().peekable();
    while let Some(signal) = rows.next() {
        if rows.peek().is_some_and(|next| next.time == signal.time) {
            let next = rows.next().unwrap();
            if signal.score > next.score {
                resolved.push(signal);
            } else if next.score > signal.score {
                resolved.push(next);
            }
        } else {
            resolved.push(signal);
        }
    }
    resolved
}

fn tema_signals(bars: &[DailyBar], ind: &Indicators, intraday: bool) -> Vec<ChartSignal> {
    if bars.len() < 30 {
        return vec![];
    }
    let acceleration = delta(&ind.tema_speed);
    let mut history = VecDeque::with_capacity(100);
    let mut baseline = vec![NA; bars.len()];
    let mut sum = 0.0;
    for (i, amount) in acceleration.iter().map(|v| v.abs()).enumerate() {
        if history.len() >= 50 {
            baseline[i] = sum / history.len() as f64;
        }
        if amount.is_finite() {
            if history.len() == 100 {
                sum -= history.pop_front().unwrap();
            }
            sum += amount;
            history.push_back(amount);
        }
    }
    let mut signals = vec![];
    for buy in [true, false] {
        let sign = if buy { 1.0 } else { -1.0 };
        let mut last = None;
        let mut strong = false;
        let mut confirmed = false;
        for (i, bar) in bars.iter().enumerate().skip(3) {
            let crosses = crossed(&ind.tema_speed, i, 0.0, buy);
            let warning = ind.tema_speed[i] * sign < 0.0 && crossed(&acceleration, i, 0.0, buy);
            if !crosses && !warning {
                continue;
            }
            if last.is_none_or(|previous| i - previous > 20) {
                (strong, confirmed) = (false, false);
            }
            last = Some(i);
            strong |= baseline[i] > 0.0 && acceleration[i] * sign > 2.5 * baseline[i];
            if crosses
                && !confirmed
                && (intraday || ind.ma20[i].is_nan() || (bar.close - ind.ma20[i]) * sign > 0.0)
            {
                confirmed = true;
                if !strong {
                    let kind = if buy {
                        SignalKind::TemaBuy
                    } else {
                        SignalKind::TemaSell
                    };
                    signals.push(new_signal(
                        bar,
                        kind,
                        buy,
                        0,
                        vec!["TEMA 速度温和穿越零轴".into()],
                    ));
                }
            }
        }
    }
    signals
}

pub(crate) fn compute_signals(
    bars: &[DailyBar],
    period: KlinePeriod,
    rules: &SignalRules,
) -> Vec<ChartSignal> {
    let ind = Indicators::calculate(bars, period.is_minute(), extended_resonance(period));
    signal_list(bars, period, rules, &ind, &patterns(bars))
}

fn patterns(bars: &[DailyBar]) -> Vec<Option<(bool, &'static str)>> {
    (0..bars.len()).map(|i| candle_pattern(bars, i)).collect()
}

fn signal_list(
    bars: &[DailyBar],
    period: KlinePeriod,
    rules: &SignalRules,
    ind: &Indicators,
    patterns: &[Option<(bool, &'static str)>],
) -> Vec<ChartSignal> {
    let mut result = resonance(bars, ind, period, rules, patterns);
    result.extend(tema_signals(bars, ind, period.is_minute()));
    result.sort_by(|a, b| a.time.cmp(&b.time));
    result
}

pub(crate) fn market_resonance(
    bars: &[DailyBar],
    period: KlinePeriod,
    sensitivity: u8,
) -> Vec<ChartSignal> {
    let indicators = Indicators::calculate(bars, period.is_minute(), extended_resonance(period));
    let rules = SignalRules {
        sensitivity,
        ..SignalRules::default()
    };
    resonance(bars, &indicators, period, &rules, &patterns(bars))
}

#[derive(Clone, Copy)]
struct Pending {
    start: usize,
    trigger: f64,
    stop: f64,
}

fn reversal_annotations(bars: &[DailyBar], ind: &Indicators, out: &mut Vec<Annotation>) {
    const STUDIES: [(&str, &str); 4] = [
        ("falseBreak", "假突破"),
        ("exhaustion", "衰竭量"),
        ("double", "双底/双顶"),
        ("rsiSwing", "RSI摆动"),
    ];
    for bullish in [true, false] {
        let sign = if bullish { 1.0 } else { -1.0 };
        let low = |i: usize| if bullish { bars[i].low } else { -bars[i].high };
        let high = |i: usize| if bullish { bars[i].high } else { -bars[i].low };
        let close = |i: usize| sign * bars[i].close;
        let open = |i: usize| sign * bars[i].open;
        let emit = |out: &mut Vec<Annotation>, study: usize, index, state| {
            let (study, label) = STUDIES[study];
            out.push(Annotation {
                index,
                study,
                label,
                bullish,
                state,
                from: None,
            });
        };
        let mut pending: [Option<Pending>; 3] = [None; 3];
        let mut last_pivot: Option<usize> = None;
        let mut swing: Option<(usize, u8, f64, f64, f64)> = None;
        for (i, bar) in bars.iter().enumerate() {
            let previous = pending;
            for (study, state) in pending.iter_mut().enumerate() {
                if let Some(p) = state {
                    if close(i) < p.stop || i - p.start > 10 {
                        emit(out, study, i, "invalid");
                        *state = None;
                    } else if close(i) > p.trigger {
                        emit(out, study, i, "confirm");
                        *state = None;
                    }
                }
            }
            if i >= 20 {
                let level = (i - 20..i).map(low).fold(f64::INFINITY, f64::min);
                if previous[0].is_none() && low(i) < level {
                    if close(i) > level {
                        emit(out, 0, i, "confirm");
                    } else {
                        pending[0] = Some(Pending {
                            start: i,
                            trigger: level,
                            stop: low(i),
                        });
                        emit(out, 0, i, "warning");
                    }
                }
                if previous[1].is_none() && close(i) < close(i - 5) {
                    let average = ind.volume[i - 20..i].iter().sum::<f64>() / 20.0;
                    let range = high(i) - low(i);
                    let hammer = range > 0.0
                        && open(i).min(close(i)) - low(i) >= 0.5 * range
                        && high(i) - open(i).max(close(i)) <= 0.25 * range;
                    let engulf = close(i - 1) < open(i - 1)
                        && close(i) > open(i)
                        && open(i) <= close(i - 1)
                        && close(i) >= open(i - 1);
                    if average > 0.0 && bar.volume >= average * 1.8 && (hammer || engulf) {
                        pending[1] = Some(Pending {
                            start: i,
                            trigger: high(i),
                            stop: low(i),
                        });
                        emit(out, 1, i, "warning");
                    }
                }
            }
            if i >= 4 {
                let pivot = i - 2;
                if [i - 4, i - 3, i - 1, i]
                    .into_iter()
                    .all(|j| low(pivot) < low(j))
                {
                    if let Some(first) = last_pivot
                        && pending[2].is_none()
                        && (4..=40).contains(&(pivot - first))
                        && low(first).abs() > 0.0
                        && (low(pivot) - low(first)).abs() / low(first).abs() <= 0.03
                    {
                        let trigger = (first + 1..pivot)
                            .map(high)
                            .fold(f64::NEG_INFINITY, f64::max);
                        let stop = low(first).min(low(pivot));
                        if (pivot + 1..=i).all(|j| (stop..=trigger).contains(&close(j))) {
                            pending[2] = Some(Pending {
                                start: i,
                                trigger,
                                stop,
                            });
                            emit(out, 2, i, "warning");
                        }
                    }
                    last_pivot = Some(pivot);
                }
            }
            let rsi = if bullish {
                ind.rsi[i]
            } else {
                100.0 - ind.rsi[i]
            };
            if !rsi.is_finite() {
                continue;
            }
            if let Some((start, stage, _, _, _)) = swing
                && i - start > 30
            {
                if stage == 3 {
                    emit(out, 3, i, "invalid");
                }
                swing = None;
            }
            if let Some((start, stage, mut low, mut peak, mut pullback)) = swing {
                let next = match stage {
                    0 => {
                        low = low.min(rsi);
                        if rsi >= 30.0 {
                            peak = rsi;
                            Some(1)
                        } else {
                            Some(0)
                        }
                    }
                    1 if rsi >= peak => {
                        peak = rsi;
                        Some(1)
                    }
                    1 if rsi > low => {
                        pullback = rsi;
                        Some(2)
                    }
                    2 if rsi > low && rsi <= pullback => {
                        pullback = rsi;
                        Some(2)
                    }
                    2 if rsi > low => {
                        emit(out, 3, i, "warning");
                        if rsi > peak {
                            emit(out, 3, i, "confirm");
                            None
                        } else {
                            Some(3)
                        }
                    }
                    3 if rsi <= low => {
                        emit(out, 3, i, "invalid");
                        None
                    }
                    3 if rsi > peak => {
                        emit(out, 3, i, "confirm");
                        None
                    }
                    3 => Some(3),
                    _ => None,
                };
                swing = next.map(|stage| (start, stage, low, peak, pullback));
            } else if rsi < 30.0 {
                swing = Some((i, 0, rsi, 0.0, 0.0));
            }
        }
    }
}

fn structure_annotations(bars: &[DailyBar], divergence: &[f64], out: &mut Vec<Annotation>) {
    let mut breaks = Vec::new();
    for bullish in [true, false] {
        let mut last_pivot: Option<usize> = None;
        let mut broken = false;
        let bound = |i: usize| if bullish { bars[i].low } else { -bars[i].high };
        let momentum = |i: usize| {
            if bullish {
                divergence[i]
            } else {
                -divergence[i]
            }
        };
        for (i, bar) in bars.iter().enumerate().skip(10) {
            let pivot = i - 5;
            if (i - 10..=i).all(|j| j == pivot || bound(pivot) < bound(j)) {
                if let Some(last) = last_pivot
                    && pivot - last <= 60
                    && bound(pivot) < bound(last)
                    && momentum(pivot) > momentum(last)
                {
                    out.push(Annotation {
                        index: i,
                        study: "divergence",
                        label: if bullish { "底背离" } else { "顶背离" },
                        bullish,
                        state: "confirm",
                        from: Some(last),
                    });
                }
                last_pivot = Some(pivot);
                broken = false;
            }
            if let Some(last) = last_pivot
                && !broken
                && if bullish {
                    bar.close < bars[last].low
                } else {
                    bar.close > bars[last].high
                }
            {
                breaks.push((i, !bullish, last));
                broken = true;
            }
        }
    }
    breaks.sort_unstable_by_key(|(i, _, _)| *i);
    let mut trend = None;
    for (index, bullish, last) in breaks {
        let label = if trend.is_some_and(|previous| previous != bullish) {
            "CHoCH"
        } else {
            "BOS"
        };
        trend = Some(bullish);
        out.push(Annotation {
            index,
            study: "smc",
            label,
            bullish,
            state: "confirm",
            from: Some(last),
        });
    }
}

#[tauri::command]
pub(crate) async fn chart_analysis(
    bars: Vec<DailyBar>,
    period: String,
    mut rules: SignalRules,
    divergence: String,
) -> Result<ChartAnalysis, String> {
    let period = KlinePeriod::parse(&period)?;
    rules.normalize()?;
    if bars.len() > MAX_DEEP_BARS
        || !bars
            .windows(2)
            .all(|pair| pair[0].trading_date < pair[1].trading_date)
    {
        return Err("K 线序列必须有序且长度在允许范围内。".into());
    }
    tauri::async_runtime::spawn_blocking(move || {
        let ind = Indicators::calculate(&bars, period.is_minute(), extended_resonance(period));
        let patterns = patterns(&bars);
        let signals = signal_list(&bars, period, &rules, &ind, &patterns);
        let mut annotations = Vec::new();
        let (mut up, mut down) = (0, 0);
        const TD: [&str; 9] = ["1", "2", "3", "4", "5", "6", "7", "8", "9"];
        for (i, bar) in bars.iter().enumerate() {
            if let Some((bullish, label)) = patterns[i] {
                annotations.push(Annotation {
                    index: i,
                    study: "patterns",
                    label,
                    bullish,
                    state: "confirm",
                    from: None,
                });
            }
            if i >= 4 {
                up = if bar.close > bars[i - 4].close && up < 9 {
                    up + 1
                } else {
                    0
                };
                down = if bar.close < bars[i - 4].close && down < 9 {
                    down + 1
                } else {
                    0
                };
                let count = up + down;
                if count > 0 {
                    annotations.push(Annotation {
                        index: i,
                        study: "td",
                        label: TD[count - 1],
                        bullish: down > 0,
                        state: "confirm",
                        from: None,
                    });
                }
            }
        }
        reversal_annotations(&bars, &ind, &mut annotations);
        structure_annotations(
            &bars,
            match divergence.as_str() {
                "macd" => &ind.macd,
                "kdj" => &ind.j,
                _ => &ind.rsi,
            },
            &mut annotations,
        );
        let lines = [
            ("ma5", ind.ma5),
            ("ma20", ind.ma20),
            ("ma60", sma(&ind.close, 60)),
            ("bollHigh", ind.boll_high),
            ("bollLow", ind.boll_low),
            ("ema", ind.ema21),
            ("bbi", ind.bbi),
            ("supertrend", ind.supertrend),
            ("dif", ind.dif),
            ("dea", ind.dea),
            ("macd", ind.macd),
            ("kdjK", ind.k),
            ("kdjD", ind.d),
            ("kdjJ", ind.j),
            ("rsi", ind.rsi),
            ("bias", ind.bias),
            (
                "profit",
                ind.profit.into_iter().map(|v| v * 100.0).collect(),
            ),
            ("mtf", ind.mtf),
            ("weis", ind.weis),
        ]
        .into_iter()
        .map(|(key, values)| {
            (
                key,
                values
                    .into_iter()
                    .map(|v| v.is_finite().then_some(v))
                    .collect(),
            )
        })
        .collect();
        ChartAnalysis {
            signals,
            lines,
            annotations,
            smi_zone: ind.smi_zone,
            mass_zone: ind.mass_zone,
        }
    })
    .await
    .map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{Days, NaiveDate};

    fn fixture(intraday: bool) -> Vec<DailyBar> {
        let start = NaiveDate::from_ymd_opt(2025, 1, 1).unwrap();
        (0..380)
            .map(|i| {
                let value = i as f64;
                let close =
                    40.0 + 0.012 * value + 5.0 * (value * 0.09).sin() + 0.8 * (value * 0.57).cos();
                let open = close + 0.5 * (value * 1.1).sin();
                DailyBar {
                    trading_date: if intraday {
                        format!("2025-01-{:02} 10:{:02}", i / 40 + 1, i % 40)
                    } else {
                        (start + Days::new(i)).to_string()
                    },
                    open,
                    close,
                    high: open.max(close) + 0.40 + (i % 3) as f64 * 0.13,
                    low: open.min(close) - 0.45 - (i % 4) as f64 * 0.09,
                    volume: (10000 + (i * 691) % 7000) as f64 * if i % 17 == 0 { 4.0 } else { 1.0 },
                    amount: 0.0,
                    turnover_rate: None,
                    change_value: None,
                    change_percent: None,
                    amplitude: None,
                    volume_ratio: None,
                }
            })
            .collect()
    }

    #[test]
    fn phase4c_resonance_matches_legacy_replay_and_is_causal() {
        let rules = SignalRules {
            sensitivity: 4,
            ..SignalRules::default()
        };
        let minute_buys = [
            (52, 4),
            (64, 4),
            (119, 4),
            (129, 5),
            (186, 4),
            (194, 4),
            (207, 4),
            (252, 4),
            (262, 4),
            (274, 4),
            (329, 4),
            (339, 4),
            (349, 4),
        ];
        let minute_sells = [
            (91, 5),
            (102, 4),
            (159, 4),
            (289, 4),
            (300, 4),
            (357, 5),
            (367, 4),
        ];
        for (period, buys, sells) in [
            (
                KlinePeriod::Min1,
                minute_buys.as_slice(),
                minute_sells.as_slice(),
            ),
            (
                KlinePeriod::Day,
                [(207, 5)].as_slice(),
                [(25, 5)].as_slice(),
            ),
            (
                KlinePeriod::Week,
                [(207, 5)].as_slice(),
                [(25, 5)].as_slice(),
            ),
        ] {
            let bars = fixture(period.is_minute());
            let result = compute_signals(&bars, period, &rules);
            assert!(
                result
                    .iter()
                    .filter(|signal| matches!(signal.kind, SignalKind::Buy | SignalKind::Sell))
                    .all(|signal| signal.maximum == if period.is_minute() { 15 } else { 19 })
            );
            let actual = |kind| {
                result
                    .iter()
                    .filter(|signal| signal.kind == kind)
                    .map(|signal| {
                        let i = bars
                            .binary_search_by_key(&&signal.time, |bar| &bar.trading_date)
                            .unwrap();
                        assert_eq!(signal.price, bars[i].close);
                        (i, signal.score)
                    })
                    .collect::<Vec<_>>()
            };
            assert_eq!(actual(SignalKind::Buy), buys);
            assert_eq!(actual(SignalKind::Sell), sells);
            assert_eq!(
                market_resonance(&bars, period, 4),
                result
                    .iter()
                    .filter(|signal| matches!(signal.kind, SignalKind::Buy | SignalKind::Sell))
                    .cloned()
                    .collect::<Vec<_>>()
            );
            let prefix = compute_signals(&bars[..260], period, &rules);
            assert_eq!(
                prefix,
                result
                    .into_iter()
                    .filter(|s| s.time <= bars[259].trading_date)
                    .collect::<Vec<_>>()
            );
        }
    }
}
