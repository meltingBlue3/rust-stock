use serde::Serialize;

use crate::tdx_std::scan::Stock;
use crate::{
    chart_indicators::{Indicators, sma},
    tdx_mac::DailyBar,
};

pub(super) const TREND_KEYS: [&str; 5] = ["ma_align", "ma20_up", "supertrend", "adx", "donchian"];
const MIN_ENTER: f64 = 24.0;
const HYSTERESIS: f64 = 0.5;
const MIN_SAMPLES: usize = 120;
const MAX_HOLD: usize = 40;

#[derive(Clone, Copy)]
struct Threshold {
    enter: f64,
    adaptive: bool,
}

impl Threshold {
    fn from_sorted(samples: &[f64]) -> Self {
        if samples.len() < MIN_SAMPLES {
            return Self {
                enter: 27.0,
                adaptive: false,
            };
        }
        let rank = (samples.len() * 9).div_ceil(10) - 1;
        Self {
            enter: samples[rank].clamp(MIN_ENTER, 31.0),
            adaptive: true,
        }
    }

    fn exit(self) -> f64 {
        self.enter - HYSTERESIS
    }
}

fn positive_ema(values: impl IntoIterator<Item = f64>) -> Vec<f64> {
    let (mut seed, mut count, mut previous) = (0.0, 0, 0.0);
    values
        .into_iter()
        .map(|v| {
            if v <= 0.0 {
                return 0.0;
            }
            if count < 9 {
                seed += v;
                count += 1;
                if count < 9 {
                    return 0.0;
                }
                previous = seed / 9.0;
            } else {
                previous = v * 0.2 + previous * 0.8;
            }
            previous
        })
        .collect()
}

fn mass_index(bars: &[DailyBar]) -> Vec<f64> {
    let first = positive_ema(bars.iter().map(|bar| bar.high - bar.low));
    let second = positive_ema(first.iter().copied());
    let filtered = positive_ema(
        first
            .into_iter()
            .zip(second)
            .map(|(a, b)| if a > 0.0 && b > 0.0 { a / b } else { 0.0 }),
    );
    (0..bars.len())
        .map(|i| {
            if i < 24 {
                return 0.0;
            }
            let window = &filtered[i - 24..=i];
            if window.contains(&0.0) {
                0.0
            } else {
                window.iter().rev().sum()
            }
        })
        .collect()
}

fn thresholds_at(values: &[f64]) -> Vec<Threshold> {
    let mut sorted = Vec::<f64>::with_capacity(values.len());
    values
        .iter()
        .map(|&v| {
            if v > 0.0 {
                let i = sorted.partition_point(|&value| value < v);
                sorted.insert(i, v);
            }
            Threshold::from_sorted(&sorted)
        })
        .collect()
}

fn zone_step(start: &mut Option<usize>, i: usize, mi: f64, threshold: Threshold) -> bool {
    if mi <= 0.0 {
        return false;
    }
    if start.is_some() {
        if mi < threshold.exit() {
            *start = None;
        }
    } else if mi >= threshold.enter {
        *start = Some(i);
        return true;
    }
    false
}

struct Trend {
    indicators: Indicators,
    ma60: Vec<f64>,
}

impl Trend {
    fn new(bars: &[DailyBar], intraday: bool) -> Self {
        let indicators = Indicators::calculate(bars, intraday, false);
        let ma60 = sma(&indicators.close, 60);
        Self { indicators, ma60 }
    }

    fn evidence(&self, i: usize, selected: &[String]) -> Vec<Evidence> {
        let ind = &self.indicators;
        let ma20 = ind.ma20[i];
        let hits = [
            ind.close[i] > ma20 && ma20 > self.ma60[i],
            i.checked_sub(5)
                .is_some_and(|previous| ma20 > ind.ma20[previous]),
            ind.trend_dir[i] == 1,
            ind.adx[i] >= 25.0 && ind.di_plus[i] > ind.di_minus[i],
            ind.close[i] >= (ind.don_high[i] + ind.don_low[i]) / 2.0,
        ];
        TREND_KEYS
            .into_iter()
            .zip(hits)
            .filter(|(key, _)| selected.is_empty() || selected.iter().any(|s| s == key))
            .map(|(key, hit)| Evidence { key, hit })
            .collect()
    }
}

#[derive(Clone, Serialize)]
pub(super) struct Evidence {
    key: &'static str,
    hit: bool,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct MassHit {
    pub day: String,
    pub zone_start: String,
    zone_bars: usize,
    mi: f64,
    enter: f64,
    exit: f64,
    adaptive: bool,
    trend_score: usize,
    evidence: Vec<Evidence>,
    close: f64,
    change: Option<f64>,
    ma20: f64,
    ma60: f64,
    bars: usize,
}

pub(super) fn scan(
    bars: &[DailyBar],
    intraday: bool,
    selected: &[String],
    min_trend: usize,
    min_zone: usize,
    max_zone: usize,
) -> Option<MassHit> {
    let values = mass_index(bars);
    let mut samples: Vec<_> = values.iter().copied().filter(|&v| v > 0.0).collect();
    samples.sort_unstable_by(f64::total_cmp);
    let threshold = Threshold::from_sorted(&samples);
    let mut start = None;
    for (i, &mi) in values.iter().enumerate() {
        zone_step(&mut start, i, mi, threshold);
    }
    let start = start?;
    let i = bars.len() - 1;
    let zone_bars = bars.len() - start;
    if zone_bars < min_zone || (max_zone > 0 && zone_bars > max_zone) {
        return None;
    }
    let trend = Trend::new(bars, intraday);
    let evidence = trend.evidence(i, selected);
    let trend_score = evidence.iter().filter(|entry| entry.hit).count();
    if trend_score < min_trend.min(evidence.len()) {
        return None;
    }
    Some(MassHit {
        day: bars[i].trading_date.clone(),
        zone_start: bars[start].trading_date.clone(),
        zone_bars,
        mi: values[i],
        enter: threshold.enter,
        exit: threshold.exit(),
        adaptive: threshold.adaptive,
        trend_score,
        evidence,
        close: bars[i].close,
        change: bars[i].change_percent,
        ma20: trend.indicators.ma20[i],
        ma60: trend.ma60[i],
        bars: bars.len(),
    })
}

const STRATEGIES: [&str; 9] = [
    "hold3",
    "hold5",
    "hold10",
    "hold20",
    "massExit",
    "ma10Break",
    "ma20Break",
    "tp10sl8",
    "combo",
];
const HOLD_DAYS: [usize; 4] = [3, 5, 10, 20];
const BUCKETS: [&str; 5] = ["all", "gte3", "gte4", "eq5", "lte2"];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
enum CloseState {
    Triggered,
    Expired,
    Open,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Fill {
    strategy: &'static str,
    sell_date: Option<String>,
    sell_price: Option<f64>,
    mark_date: Option<String>,
    mark_price: Option<f64>,
    hold: usize,
    state: CloseState,
    reason: &'static str,
    return_pct: Option<f64>,
    estimated_return_pct: Option<f64>,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Entry {
    pub stock: Stock,
    pub signal_date: String,
    buy_price: f64,
    trend_score: usize,
    evidence: Vec<Evidence>,
    mi: f64,
    enter: f64,
    adaptive: bool,
    fills: Vec<Fill>,
}

fn fill(
    strategy: &'static str,
    bars: &[DailyBar],
    buy: usize,
    sell: usize,
    state: CloseState,
    reason: &'static str,
) -> Fill {
    let closed = state != CloseState::Open;
    let exit = &bars[sell];
    let ret = (exit.close / bars[buy].close - 1.0) * 100.0;
    Fill {
        strategy,
        state,
        reason,
        hold: sell - buy,
        sell_date: closed.then(|| exit.trading_date.clone()),
        sell_price: closed.then_some(exit.close),
        mark_date: (!closed).then(|| exit.trading_date.clone()),
        mark_price: (!closed).then_some(exit.close),
        return_pct: closed.then_some(ret),
        estimated_return_pct: (!closed).then_some(ret),
    }
}

fn simulate(
    bars: &[DailyBar],
    buy: usize,
    mi: &[f64],
    thresholds: &[Threshold],
    ma10: &[f64],
    ma20: &[f64],
) -> Vec<Fill> {
    STRATEGIES
        .into_iter()
        .enumerate()
        .map(|(strategy, key)| {
            let horizon = HOLD_DAYS.get(strategy).copied().unwrap_or(MAX_HOLD);
            for j in buy + 1..bars.len().min(buy + horizon + 1) {
                let cur = bars[j].close;
                let prev = bars[j - 1].close;
                let entry = bars[buy].close;
                let crossing = |ma: &[f64]| cur < ma[j] && prev >= ma[j - 1];
                let mass_exit = mi[j] > 0.0 && mi[j] < thresholds[j].exit();
                let reason = match strategy {
                    0..=3 if j - buy == horizon => Some("固定持有期满"),
                    4 | 8 if mass_exit => Some("MI回落确认"),
                    5 if crossing(ma10) => Some("跌破MA10"),
                    6 | 8 if crossing(ma20) => Some("跌破MA20"),
                    7 if cur <= entry * 0.92 => Some("止损-8%"),
                    7 if cur >= entry * 1.10 => Some("止盈+10%"),
                    _ => None,
                };
                if let Some(reason) = reason {
                    return fill(key, bars, buy, j, CloseState::Triggered, reason);
                }
                if j - buy == MAX_HOLD {
                    return fill(key, bars, buy, j, CloseState::Expired, "到期强平");
                }
            }
            fill(
                key,
                bars,
                buy,
                bars.len() - 1,
                CloseState::Open,
                "未平仓 · 末根估算",
            )
        })
        .collect()
}

pub(super) fn backtest(stock: &Stock, bars: &[DailyBar]) -> Vec<Entry> {
    let mi = mass_index(bars);
    let thresholds = thresholds_at(&mi);
    let trend = Trend::new(bars, false);
    let ma10 = sma(&trend.indicators.close, 10);
    let mut start = None;
    let mut entries = Vec::new();
    for (i, &v) in mi.iter().enumerate() {
        let threshold = thresholds[i];
        if zone_step(&mut start, i, v, threshold)
            && bars[i].close.is_finite()
            && bars[i].close > 0.0
        {
            let evidence = trend.evidence(i, &[]);
            entries.push(Entry {
                stock: stock.clone(),
                signal_date: bars[i].trading_date.clone(),
                buy_price: bars[i].close,
                trend_score: evidence.iter().filter(|row| row.hit).count(),
                evidence,
                mi: v,
                enter: threshold.enter,
                adaptive: threshold.adaptive,
                fills: simulate(bars, i, &mi, &thresholds, &ma10, &trend.indicators.ma20),
            });
        }
    }
    entries
}

#[derive(Default)]
pub(super) struct Aggregate {
    cells: [[Vec<(f64, usize)>; 5]; 9],
    triggered: usize,
    expired: usize,
    open: usize,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Statistics {
    cells: Vec<Cell>,
    triggered: usize,
    expired: usize,
    open: usize,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct Cell {
    strategy: &'static str,
    bucket: &'static str,
    trades: usize,
    wins: usize,
    win_rate: Option<f64>,
    avg_ret: Option<f64>,
    med_ret: Option<f64>,
    avg_win: Option<f64>,
    avg_loss: Option<f64>,
    profit_factor: Option<f64>,
    max_loss: Option<f64>,
    avg_hold: Option<f64>,
}

impl Aggregate {
    pub fn record(&mut self, entry: &Entry) {
        let score = entry.trend_score;
        let buckets = [true, score >= 3, score >= 4, score == 5, score <= 2];
        for (idx, fill) in entry.fills.iter().enumerate() {
            match fill.state {
                CloseState::Triggered => self.triggered += 1,
                CloseState::Expired => self.expired += 1,
                CloseState::Open => self.open += 1,
            }
            // The legacy matrix includes end-of-data marks in its return statistics.
            if let Some(ret) = fill.return_pct.or(fill.estimated_return_pct) {
                for (bucket, include) in buckets.into_iter().enumerate() {
                    if include {
                        self.cells[idx][bucket].push((ret, fill.hold));
                    }
                }
            }
        }
    }

    pub fn finish(mut self) -> Statistics {
        let mut cells = Vec::with_capacity(45);
        for (i, strategy) in STRATEGIES.into_iter().enumerate() {
            for (j, bucket) in BUCKETS.into_iter().enumerate() {
                let rows = &mut self.cells[i][j];
                rows.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
                let trades = rows.len();
                let wins = rows.iter().filter(|(ret, _)| *ret > 0.0).count();
                let ups: f64 = rows
                    .iter()
                    .filter(|(ret, _)| *ret > 0.0)
                    .map(|(ret, _)| ret)
                    .sum();
                let downs: f64 = rows
                    .iter()
                    .filter(|(ret, _)| *ret < 0.0)
                    .map(|(ret, _)| ret)
                    .sum();
                let median = rows.get(trades / 2).map(|(ret, _)| {
                    if trades.is_multiple_of(2) {
                        (*ret + rows[trades / 2 - 1].0) / 2.0
                    } else {
                        *ret
                    }
                });
                let average = |total: f64, count: usize| (count > 0).then(|| total / count as f64);
                cells.push(Cell {
                    strategy,
                    bucket,
                    trades,
                    wins,
                    win_rate: average(wins as f64 * 100.0, trades),
                    avg_ret: average(ups + downs, trades),
                    med_ret: median,
                    avg_win: average(ups, wins),
                    avg_loss: average(downs, trades - wins),
                    profit_factor: if downs < 0.0 {
                        Some(ups / -downs)
                    } else if ups > 0.0 {
                        Some(99.0)
                    } else {
                        None
                    },
                    max_loss: rows.first().map(|(ret, _)| ret.min(0.0)),
                    avg_hold: average(
                        rows.iter().map(|(_, hold)| hold).sum::<usize>() as f64,
                        trades,
                    ),
                });
            }
        }
        Statistics {
            cells,
            triggered: self.triggered,
            expired: self.expired,
            open: self.open,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bar(i: usize, close: f64) -> DailyBar {
        DailyBar {
            trading_date: format!("bar{i}"),
            open: close,
            high: close + 0.3,
            low: close - 0.3,
            close,
            volume: 0.0,
            amount: 0.0,
            turnover_rate: None,
            change_value: None,
            change_percent: None,
            amplitude: None,
            volume_ratio: None,
        }
    }

    #[test]
    fn thresholds_only_use_prefix_and_state_enters_once() {
        let mut series = vec![25.0; 120];
        series.extend([26.0; 4]);
        series.extend([24.0, 25.0]);
        let expected: Vec<_> = thresholds_at(&series)
            .into_iter()
            .map(|v| v.enter)
            .collect();
        series.extend([35.0; 150]);
        let actual = thresholds_at(&series);
        assert_eq!(
            actual[..expected.len()]
                .iter()
                .map(|v| v.enter)
                .collect::<Vec<_>>(),
            expected
        );
        assert!(!actual[118].adaptive);
        assert!(actual[119].adaptive);
        let mut upper = None;
        let starts: Vec<_> = series
            .iter()
            .zip(actual)
            .enumerate()
            .filter_map(|(i, (&v, t))| zone_step(&mut upper, i, v, t).then_some(i))
            .collect();
        assert_eq!(&starts[..2], &[119, 125]);
    }

    #[test]
    fn pairs_record_exact_exit_force_close_and_unrealized_mark() {
        let bars: Vec<_> = (0..45)
            .map(|i| bar(i, if i >= 5 { 111.0 } else { 100.0 }))
            .collect();
        let mi = vec![28.0; bars.len()];
        let thresholds = thresholds_at(&mi);
        let ma = vec![f64::NAN; bars.len()];
        let fills = simulate(&bars, 0, &mi, &thresholds, &ma, &ma);
        assert_eq!(fills[0].sell_date.as_deref(), Some("bar3"));
        assert_eq!(fills[4].state, CloseState::Expired);
        assert_eq!(fills[4].hold, 40);
        assert_eq!(fills[7].sell_date.as_deref(), Some("bar5"));
        assert!((fills[7].return_pct.unwrap() - 11.0).abs() < 1e-10);
        let open = simulate(&bars, 43, &mi, &thresholds, &ma, &ma);
        assert_eq!(open[0].state, CloseState::Open);
        assert_eq!(open[0].mark_date.as_deref(), Some("bar44"));
        assert_eq!(open[0].return_pct, None);
        assert_eq!(open[0].estimated_return_pct, Some(0.0));
    }

    #[test]
    fn replays_legacy_mass_signals_and_all_exit_strategies() {
        use crate::tdx_mac::Market;

        // Expected values from the pinned Go MASS scan/backtest on the same 300 bars.
        let stock = Stock {
            market: Market::Sh,
            code: "600519".into(),
            name: "测试标的".into(),
        };
        let bars: Vec<_> = (0..300)
            .map(|i| {
                let x = i as f64;
                let close = 100.0 + 0.07 * x + 3.0 * (x * 0.08).sin();
                let spread = if i >= 290 {
                    9.0
                } else if i % 67 >= 47 {
                    5.0
                } else {
                    1.0
                };
                let mut row = bar(i, close);
                row.high = close + spread / 2.0;
                row.low = close - spread / 2.0;
                row
            })
            .collect();
        let near = |actual: f64, expected: f64| {
            assert!((actual - expected).abs() < 1e-9, "{actual} != {expected}")
        };
        let hit = scan(&bars[..270], false, &[], 3, 4, 7).unwrap();
        assert_eq!(
            (hit.zone_start.as_str(), hit.zone_bars, hit.trend_score),
            ("bar266", 4, 3)
        );
        near(hit.mi, 30.487897831110);
        near(hit.enter, 30.237736790443);
        near(hit.exit, 29.737736790443);
        assert!(scan(&bars, false, &[], 1, 0, 0).is_none());

        let entries = backtest(&stock, &bars);
        let expected = [
            (53, 0, [56, 58, 63, 73, 78, 93, 93, 93, 78]),
            (121, 1, [124, 126, 131, 141, 145, 161, 161, 161, 145]),
            (199, 1, [202, 204, 209, 219, 207, 239, 239, 239, 207]),
            (266, 4, [269, 271, 276, 286, 274, 299, 299, 299, 274]),
        ];
        assert_eq!(entries.len(), expected.len());
        for (entry, (buy, trend, sell)) in entries.iter().zip(expected) {
            assert_eq!(entry.signal_date, bars[buy].trading_date);
            assert_eq!(entry.trend_score, trend);
            for (fill, sell_idx) in entry.fills.iter().zip(sell) {
                assert_eq!(
                    fill.sell_date.as_ref().or(fill.mark_date.as_ref()),
                    Some(&bars[sell_idx].trading_date)
                );
                assert_eq!(fill.hold, sell_idx - buy);
                near(
                    fill.return_pct.or(fill.estimated_return_pct).unwrap(),
                    (bars[sell_idx].close - bars[buy].close) / bars[buy].close * 100.0,
                );
            }
        }
        let mut aggregate = Aggregate::default();
        for entry in &entries {
            aggregate.record(entry);
        }
        let stats = aggregate.finish();
        assert_eq!(
            (
                stats.cells.len(),
                stats.triggered,
                stats.expired,
                stats.open
            ),
            (45, 24, 9, 3)
        );
        let hold3 = &stats.cells[0];
        assert_eq!(hold3.trades, 4);
        near(hold3.avg_ret.unwrap(), -0.29935728634575);
    }
}
