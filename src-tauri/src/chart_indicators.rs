use chrono::{Datelike, NaiveDate};

use crate::tdx_mac::DailyBar;

pub(super) const NA: f64 = f64::NAN;

pub(super) fn window(values: &[f64], i: usize, size: usize) -> &[f64] {
    &values[(i + 1).saturating_sub(size)..=i]
}

fn average(values: &[f64]) -> f64 {
    values.iter().sum::<f64>() / values.len() as f64
}

pub(super) fn sma(values: &[f64], size: usize) -> Vec<f64> {
    (0..values.len())
        .map(|i| {
            if i + 1 < size {
                NA
            } else {
                average(window(values, i, size))
            }
        })
        .collect()
}

pub(super) fn ema(values: &[f64], size: usize) -> Vec<f64> {
    let alpha = 2.0 / (size + 1) as f64;
    let mut previous = NA;
    values
        .iter()
        .enumerate()
        .map(|(i, &value)| {
            if !value.is_finite() {
                return NA;
            }
            previous = if previous.is_nan() {
                if i + 1 < size {
                    NA
                } else {
                    average(window(values, i, size))
                }
            } else {
                value * alpha + previous * (1.0 - alpha)
            };
            previous
        })
        .collect()
}

fn wilder(values: &[f64], size: usize) -> Vec<f64> {
    let mut previous = NA;
    values
        .iter()
        .enumerate()
        .map(|(i, &value)| {
            previous = if previous.is_nan() {
                if i + 1 < size {
                    NA
                } else {
                    average(window(values, i, size))
                }
            } else {
                (previous * (size - 1) as f64 + value) / size as f64
            };
            previous
        })
        .collect()
}

fn extreme(values: &[f64], high: bool) -> f64 {
    if high {
        values.iter().copied().fold(f64::NEG_INFINITY, f64::max)
    } else {
        values.iter().copied().fold(f64::INFINITY, f64::min)
    }
}

pub(super) fn delta(values: &[f64]) -> Vec<f64> {
    std::iter::once(NA)
        .chain(values.windows(2).map(|pair| pair[1] - pair[0]))
        .take(values.len())
        .collect()
}

pub(super) struct Indicators {
    pub close: Vec<f64>,
    pub volume: Vec<f64>,
    pub ma5: Vec<f64>,
    pub ma20: Vec<f64>,
    pub boll_high: Vec<f64>,
    pub boll_low: Vec<f64>,
    pub ema21: Vec<f64>,
    pub bbi: Vec<f64>,
    pub dif: Vec<f64>,
    pub dea: Vec<f64>,
    pub macd: Vec<f64>,
    pub k: Vec<f64>,
    pub d: Vec<f64>,
    pub j: Vec<f64>,
    pub rsi: Vec<f64>,
    pub atr: Vec<f64>,
    pub chop: Vec<f64>,
    pub tema_speed: Vec<f64>,
    pub trix_slope: Vec<f64>,
    pub cci: Vec<f64>,
    pub adx: Vec<f64>,
    pub di_plus: Vec<f64>,
    pub di_minus: Vec<f64>,
    pub vwap: Vec<f64>,
    pub volume_ma: Vec<f64>,
    pub don_high: Vec<f64>,
    pub don_low: Vec<f64>,
    pub mfi: Vec<f64>,
    pub cmf: Vec<f64>,
    pub supertrend: Vec<f64>,
    pub trend_dir: Vec<i8>,
    pub smi_zone: Vec<i8>,
    pub smi_turn: Vec<i8>,
    pub mass_zone: Vec<bool>,
    pub bias: Vec<f64>,
    pub profit: Vec<f64>,
    pub mtf: Vec<f64>,
    pub weis: Vec<f64>,
}

#[derive(Clone)]
struct Prices {
    high: Vec<f64>,
    low: Vec<f64>,
    close: Vec<f64>,
}

impl Prices {
    fn from_bars(bars: &[DailyBar]) -> Self {
        Self {
            high: bars.iter().map(|b| b.high).collect(),
            low: bars.iter().map(|b| b.low).collect(),
            close: bars.iter().map(|b| b.close).collect(),
        }
    }

    fn bounds(&self, i: usize, size: usize) -> (f64, f64) {
        (
            extreme(window(&self.high, i, size), true),
            extreme(window(&self.low, i, size), false),
        )
    }

    fn kdj(&self) -> (Vec<f64>, Vec<f64>) {
        let (mut k, mut d) = (50.0, 50.0);
        (0..self.close.len())
            .map(|i| {
                if i < 8 {
                    return (NA, NA);
                }
                let (hi, lo) = self.bounds(i, 9);
                let raw = if hi == lo {
                    50.0
                } else {
                    (self.close[i] - lo) / (hi - lo) * 100.0
                };
                k = (2.0 * k + raw) / 3.0;
                d = (2.0 * d + k) / 3.0;
                (k, d)
            })
            .unzip()
    }
}

fn macd(close: &[f64]) -> (Vec<f64>, Vec<f64>) {
    let dif: Vec<_> = ema(close, 12)
        .into_iter()
        .zip(ema(close, 26))
        .map(|(a, b)| a - b)
        .collect();
    let dea = ema(&dif, 9);
    (dif, dea)
}

fn rsi(close: &[f64]) -> Vec<f64> {
    let change = delta(close);
    (0..close.len())
        .map(|i| {
            if i < 14 {
                return NA;
            }
            let (gains, losses) = window(&change, i, 14)
                .iter()
                .fold((0.0, 0.0), |(g, l), &x| (g + x.max(0.0), l + (-x).max(0.0)));
            if losses == 0.0 {
                100.0
            } else {
                100.0 - 100.0 / (1.0 + gains / losses)
            }
        })
        .collect()
}

fn factor_scores(prices: &Prices) -> Vec<f64> {
    let close = &prices.close;
    let ma5 = sma(close, 5);
    let ma20 = sma(close, 20);
    let (dif, dea) = macd(close);
    let (k, d) = prices.kdj();
    let rsi = rsi(close);
    (0..close.len())
        .map(|i| {
            let factors = [
                close[i] - ma20[i],
                ma5[i] - ma20[i],
                dif[i] - dea[i],
                rsi[i] - 50.0,
                k[i] - d[i],
                i.checked_sub(10).map_or(NA, |j| close[i] - close[j]),
            ];
            let available = factors.iter().filter(|v| v.is_finite()).count();
            factors.iter().filter(|&&v| v > 0.0).count() as f64 * 100.0 / available as f64
        })
        .collect()
}

fn mtf_scores(bars: &[DailyBar], prices: &Prices) -> Vec<f64> {
    let base = factor_scores(prices);
    let mut weeks = Prices {
        high: vec![],
        low: vec![],
        close: vec![],
    };
    let mut last_week = None;
    let mut indices = vec![None; bars.len()];
    for (i, bar) in bars.iter().enumerate() {
        let Some(date) = bar
            .trading_date
            .get(..10)
            .and_then(|s| NaiveDate::parse_from_str(s, "%Y-%m-%d").ok())
        else {
            continue;
        };
        let week = date.iso_week();
        if Some(week) != last_week {
            weeks.high.push(bar.high);
            weeks.low.push(bar.low);
            weeks.close.push(bar.close);
            last_week = Some(week);
        } else {
            let j = weeks.close.len() - 1;
            weeks.high[j] = weeks.high[j].max(bar.high);
            weeks.low[j] = weeks.low[j].min(bar.low);
            weeks.close[j] = bar.close;
        }
        indices[i] = weeks.close.len().checked_sub(2);
    }
    let higher = factor_scores(&weeks);
    base.into_iter()
        .zip(indices)
        .map(|(score, index)| {
            let previous =
                index.and_then(|j| higher[..=j].iter().rev().copied().find(|v| v.is_finite()));
            previous.map_or(score, |value| {
                if score.is_finite() {
                    (score + value) / 2.0
                } else {
                    value
                }
            })
        })
        .collect()
}

fn profit_ratios(bars: &[DailyBar]) -> Vec<f64> {
    const BINS: usize = 50;
    let mut weights = [0.0; BINS];
    let (mut low, mut high) = (f64::INFINITY, 0.0_f64);
    let mut has_turnover = false;
    bars.iter()
        .map(|bar| {
            if bar.low <= 0.0 || bar.high < bar.low {
                return NA;
            }
            let old_low = low;
            let old_width = (high - low) / BINS as f64;
            low = low.min(bar.low);
            high = high.max(bar.high).max(low * 1.000001);
            let width = (high - low) / BINS as f64;
            let index = |price: f64| (((price - low) / width) as usize).min(BINS - 1);
            if old_width > 0.0 && (old_low != low || old_width != width) {
                let old = weights;
                weights.fill(0.0);
                for (j, weight) in old.into_iter().enumerate() {
                    weights[index(old_low + (j as f64 + 0.5) * old_width)] += weight;
                }
            }
            let turnover = bar.turnover_rate.unwrap_or_default() / 100.0;
            has_turnover |= turnover > 0.0;
            for weight in &mut weights {
                *weight *= 1.0 - turnover.clamp(0.0, 0.98);
            }
            let first = index(bar.low);
            let last = index(bar.high);
            let avg = bar.amount / bar.volume;
            let center = if (bar.low..=bar.high).contains(&avg) {
                avg
            } else {
                (bar.open + bar.high + bar.low + bar.close) / 4.0
            };
            let span = (bar.high - bar.low).max(width);
            let kernel =
                |j| (1.0 - ((low + (j as f64 + 0.5) * width - center).abs() / span)).max(0.05);
            let sum: f64 = (first..=last).map(kernel).sum();
            for (j, weight) in weights.iter_mut().enumerate().take(last + 1).skip(first) {
                *weight += kernel(j) * bar.volume / sum;
            }
            if !has_turnover {
                return NA;
            }
            let total = weights.iter().sum::<f64>();
            let profitable = weights
                .iter()
                .enumerate()
                .take_while(|(j, _)| low + (*j as f64 + 0.5) * width <= bar.close)
                .map(|(_, w)| w)
                .sum::<f64>();
            if total > 0.0 { profitable / total } else { NA }
        })
        .collect()
}

impl Indicators {
    pub fn calculate(bars: &[DailyBar], intraday: bool, extended: bool) -> Self {
        let prices = Prices::from_bars(bars);
        let close = &prices.close;
        let n = bars.len();
        let volume: Vec<_> = bars.iter().map(|bar| bar.volume).collect();
        let ma5 = sma(close, 5);
        let ma20 = sma(close, 20);
        let boll_deviation = (0..n)
            .map(|i| {
                let variance = window(close, i, 20)
                    .iter()
                    .map(|price| (price - ma20[i]).powi(2))
                    .sum::<f64>()
                    / 20.0;
                2.0 * variance.sqrt()
            })
            .collect::<Vec<_>>();
        let boll_high = (0..n).map(|i| ma20[i] + boll_deviation[i]).collect();
        let boll_low = (0..n).map(|i| ma20[i] - boll_deviation[i]).collect();
        let ema21 = ema(close, 21);
        let ema_2 = ema(&ema21, 21);
        let ema_3 = ema(&ema_2, 21);
        let tema: Vec<_> = (0..n)
            .map(|i| 3.0 * ema21[i] - 3.0 * ema_2[i] + ema_3[i])
            .collect();
        let tr: Vec<_> = bars
            .iter()
            .enumerate()
            .map(|(i, bar)| {
                let prev = if i > 0 { close[i - 1] } else { bar.open };
                (bar.high - bar.low)
                    .max((bar.high - prev).abs())
                    .max((bar.low - prev).abs())
            })
            .collect();
        let atr = wilder(&tr, 14);
        let tema_speed = (0..n)
            .map(|i| {
                if i < 2 || atr[i] <= 0.0 {
                    NA
                } else {
                    (tema[i] - tema[i - 2]) / 2.0 / atr[i]
                }
            })
            .collect();
        let triple = ema(&ema(&ema(close, 15), 15), 15);
        let trix: Vec<_> = (0..n)
            .map(|i| {
                if i == 0 || triple[i - 1] == 0.0 {
                    NA
                } else {
                    triple[i] / triple[i - 1] - 1.0
                }
            })
            .collect();
        let trix_slope = delta(&trix);
        let (dif, dea) = macd(close);
        let macd = (0..n).map(|i| 2.0 * (dif[i] - dea[i])).collect();
        let (k, d) = prices.kdj();
        let j = (0..n).map(|i| 3.0 * k[i] - 2.0 * d[i]).collect();
        let [ma3, ma6, ma12, ma24] = [3, 6, 12, 24].map(|size| sma(close, size));
        let bbi = (0..n)
            .map(|i| (ma3[i] + ma6[i] + ma12[i] + ma24[i]) / 4.0)
            .collect();
        let bias = (0..n).map(|i| 100.0 * (close[i] / ma6[i] - 1.0)).collect();
        let (don_high, don_low) = (0..n)
            .map(|i| {
                if i < 19 {
                    (NA, NA)
                } else {
                    prices.bounds(i, 20)
                }
            })
            .unzip();
        let chop = (0..n)
            .map(|i| {
                if i < 13 {
                    return NA;
                }
                let (hi, lo) = prices.bounds(i, 14);
                let sum: f64 = window(&tr, i, 14).iter().sum();
                if hi <= lo || sum <= 0.0 {
                    NA
                } else {
                    100.0 * (sum / (hi - lo)).ln() / 14.0_f64.ln()
                }
            })
            .collect();
        let moves = |high: bool| {
            (0..n)
                .map(|i| {
                    if i == 0 {
                        return 0.0;
                    }
                    let up = prices.high[i] - prices.high[i - 1];
                    let down = prices.low[i - 1] - prices.low[i];
                    let (value, other) = if high { (up, down) } else { (down, up) };
                    if value > other && value > 0.0 {
                        value
                    } else {
                        0.0
                    }
                })
                .collect::<Vec<_>>()
        };
        let di = |high| {
            wilder(&moves(high), 14)
                .into_iter()
                .zip(&atr)
                .map(|(m, &a)| if a > 0.0 { m * 100.0 / a } else { NA })
                .collect::<Vec<_>>()
        };
        let di_plus = di(true);
        let di_minus = di(false);
        let dx: Vec<_> = (13..n)
            .map(|i| {
                let sum = di_plus[i] + di_minus[i];
                if sum > 0.0 {
                    100.0 * (di_plus[i] - di_minus[i]).abs() / sum
                } else {
                    0.0
                }
            })
            .collect();
        let adx = std::iter::repeat_n(NA, n.min(13))
            .chain(wilder(&dx, 14))
            .collect();
        let typical: Vec<_> = bars
            .iter()
            .map(|b| (b.high + b.low + b.close) / 3.0)
            .collect();
        let cci = (0..n)
            .map(|i| {
                if i < 19 {
                    return NA;
                }
                let slice = window(&typical, i, 20);
                let mean = average(slice);
                let mad = slice.iter().map(|v| (v - mean).abs()).sum::<f64>() / 20.0;
                if mad == 0.0 {
                    0.0
                } else {
                    (typical[i] - mean) / (0.015 * mad)
                }
            })
            .collect();
        let flow: Vec<_> = (0..n).map(|i| typical[i] * volume[i]).collect();
        let (mut day_start, mut day_volume, mut day_flow) = (0, 0.0, 0.0);
        let vwap = (0..n)
            .map(|i| {
                if !intraday {
                    return if i < 19 {
                        NA
                    } else {
                        window(&flow, i, 20).iter().sum::<f64>()
                            / window(&volume, i, 20).iter().sum::<f64>()
                    };
                }
                if i > 0 && bars[i].trading_date.get(..10) != bars[i - 1].trading_date.get(..10) {
                    (day_start, day_volume, day_flow) = (i, 0.0, 0.0);
                }
                day_volume += volume[i];
                day_flow += flow[i];
                if i + 1 - day_start < 5 || day_volume <= 0.0 {
                    NA
                } else {
                    day_flow / day_volume
                }
            })
            .collect();
        let mfi = (0..n)
            .map(|i| {
                if i < 14 {
                    return NA;
                }
                let (mut pos, mut neg) = (0.0, 0.0);
                for j in i - 13..=i {
                    if typical[j] > typical[j - 1] {
                        pos += flow[j];
                    }
                    if typical[j] < typical[j - 1] {
                        neg += flow[j];
                    }
                }
                if neg == 0.0 {
                    100.0
                } else {
                    100.0 - 100.0 / (1.0 + pos / neg)
                }
            })
            .collect();
        let cmf_flow: Vec<_> = bars
            .iter()
            .map(|b| {
                if b.high == b.low {
                    0.0
                } else {
                    (2.0 * b.close - b.low - b.high) / (b.high - b.low) * b.volume
                }
            })
            .collect();
        let cmf = (0..n)
            .map(|i| {
                if i < 19 {
                    NA
                } else {
                    window(&cmf_flow, i, 20).iter().sum::<f64>()
                        / window(&volume, i, 20).iter().sum::<f64>()
                }
            })
            .collect();
        let (mut upper, mut lower, mut dir) = (NA, NA, 0);
        let (supertrend, trend_dir) = wilder(&tr, 10)
            .into_iter()
            .enumerate()
            .map(|(i, atr)| {
                if atr.is_nan() {
                    return (NA, 0);
                }
                let middle = (prices.high[i] + prices.low[i]) / 2.0;
                let (new_upper, new_lower) = (middle + 3.0 * atr, middle - 3.0 * atr);
                if upper.is_nan() || new_upper < upper || close[i - 1] > upper {
                    upper = new_upper;
                }
                if lower.is_nan() || new_lower > lower || close[i - 1] < lower {
                    lower = new_lower;
                }
                dir = if dir == 0
                    || (dir == 1 && close[i] >= lower)
                    || (dir == -1 && close[i] > upper)
                {
                    1
                } else {
                    -1
                };
                (if dir > 0 { lower } else { upper }, dir)
            })
            .unzip();
        let smi_raw: Vec<_> = (0..n)
            .map(|i| {
                if i < 13 {
                    return NA;
                }
                let (hi, lo) = prices.bounds(i, 14);
                if hi == lo {
                    NA
                } else {
                    200.0 * (close[i] - (hi + lo) / 2.0) / (hi - lo)
                }
            })
            .collect();
        let smi = ema(&smi_raw, 3);
        let smi_signal = ema(&smi, 3);
        let mut armed: Option<(i8, usize)> = None;
        let (smi_zone, smi_turn) = (0..n)
            .map(|i| {
                let v = smi[i];
                if v.is_nan() {
                    return (0, 0);
                }
                let mut sample: Vec<_> = window(&smi, i, 300)
                    .iter()
                    .copied()
                    .filter(|x| x.is_finite())
                    .collect();
                let (bottom, top) = if sample.len() >= 120 {
                    let k = (sample.len() as f64 * 0.2).round() as usize;
                    let back = sample.len() - k;
                    let bottom = *sample.select_nth_unstable_by(k - 1, f64::total_cmp).1;
                    let top = *sample.select_nth_unstable_by(back, f64::total_cmp).1;
                    (bottom, top)
                } else {
                    (-40.0, 40.0)
                };
                let zone = if v <= bottom {
                    1
                } else if v >= top {
                    -1
                } else {
                    0
                };
                if zone != 0 && armed.is_none_or(|(direction, _)| direction != zone) {
                    armed = Some((zone, i));
                }
                if zone == -1 {
                    return (zone, 0);
                }
                if let Some((direction, start)) = armed {
                    if i - start > 10 {
                        armed = None;
                    } else if (direction == 1 && v > bottom && v > smi_signal[i])
                        || (direction == -1 && v < top && v < smi_signal[i])
                    {
                        armed = None;
                        return (zone, direction);
                    }
                }
                (zone, 0)
            })
            .unzip();
        let spread: Vec<_> = bars.iter().map(|b| b.high - b.low).collect();
        let smoothed = ema(&spread, 9);
        let mass_ratio: Vec<_> = smoothed
            .iter()
            .zip(ema(&smoothed, 9))
            .map(|(&a, b)| a / b)
            .collect();
        let mut mass_armed = false;
        let mass_zone = (0..n)
            .map(|i| {
                let mass = if i < 24 {
                    NA
                } else {
                    window(&mass_ratio, i, 25).iter().sum()
                };
                mass_armed |= mass > 27.0;
                let reversal = mass_armed && mass < 26.5;
                if reversal {
                    mass_armed = false;
                }
                mass_armed || reversal
            })
            .collect();
        let (mut wave_dir, mut wave_total, mut pivot) =
            (1.0, 0.0, close.first().copied().unwrap_or(0.0));
        let weis = (0..n)
            .map(|i| {
                let price = close[i];
                if (wave_dir > 0.0 && price < pivot * 0.95)
                    || (wave_dir < 0.0 && price > pivot * 1.05)
                {
                    (wave_dir, wave_total, pivot) = (-wave_dir, 0.0, price);
                }
                pivot = if wave_dir > 0.0 {
                    pivot.max(price)
                } else {
                    pivot.min(price)
                };
                wave_total += volume[i];
                wave_total * wave_dir
            })
            .collect();
        Self {
            close: close.clone(),
            volume_ma: sma(&volume, 5),
            volume,
            ma5,
            ma20,
            boll_high,
            boll_low,
            ema21,
            bbi,
            dif,
            dea,
            macd,
            k,
            d,
            j,
            rsi: rsi(close),
            atr,
            chop,
            tema_speed,
            trix_slope,
            cci,
            adx,
            di_plus,
            di_minus,
            vwap,
            don_high,
            don_low,
            mfi,
            cmf,
            supertrend,
            trend_dir,
            smi_zone,
            smi_turn,
            mass_zone,
            bias,
            profit: if extended {
                profit_ratios(bars)
            } else {
                vec![NA; n]
            },
            mtf: if extended {
                mtf_scores(bars, &prices)
            } else {
                vec![NA; n]
            },
            weis,
        }
    }
}

pub(super) fn candle_pattern(bars: &[DailyBar], i: usize) -> Option<(bool, &'static str)> {
    if i < 2 {
        return None;
    }
    let (older, previous, bar) = (&bars[i - 2], &bars[i - 1], &bars[i]);
    let (o, c, h, l) = (bar.open, bar.close, bar.high, bar.low);
    let (o1, c1, o2, c2) = (older.open, older.close, previous.open, previous.close);
    let (body, body1, body2) = ((c - o).abs(), (c1 - o1).abs(), (c2 - o2).abs());
    if h <= l {
        return None;
    }
    if body2 <= body1 * 0.6 {
        if c1 < o1 && c > o && o2 <= c1 && c > (o1 + c1) / 2.0 {
            return Some((true, "启明星"));
        }
        if c1 > o1 && c < o && o2 >= c1 && c < (o1 + c1) / 2.0 {
            return Some((false, "黄昏星"));
        }
    }
    if i >= 3 {
        if c1 > o1
            && c2 > o2
            && c > o
            && c > c2
            && c2 > c1
            && o2 > o1
            && o2 < c1
            && o > o2
            && o < c2
            && h - c <= body.max((h - l) * 0.15) * 1.5
        {
            return Some((true, "红三兵"));
        }
        if c1 < o1
            && c2 < o2
            && c < o
            && c < c2
            && c2 < c1
            && o2 < o1
            && o2 > c1
            && o < o2
            && o > c2
        {
            return Some((false, "三只乌鸦"));
        }
    }
    if body2 > 0.0 && body > body2 {
        if c2 < o2 && c > o && c >= o2 && o <= c2 {
            return Some((true, "看涨吞没"));
        }
        if c2 > o2 && c < o && c <= o2 && o >= c2 {
            return Some((false, "看跌吞没"));
        }
    }
    if i >= 5 && body > 0.0 {
        let down = c < bars[i - 5].close;
        let upper = h - c.max(o);
        let lower = c.min(o) - l;
        if lower >= body * 2.0 && upper <= body {
            return Some((down, if down { "锤头" } else { "上吊线" }));
        }
        if upper >= body * 2.0 && lower <= body {
            return Some((down, if down { "倒锤头" } else { "流星" }));
        }
    }
    None
}
