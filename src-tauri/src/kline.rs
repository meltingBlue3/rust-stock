use chrono::{Duration, NaiveDate, NaiveDateTime};
use serde::{Deserialize, Serialize};

use crate::{
    instrument::Instrument,
    tdx_mac::{
        Adjust, DailyBar, DailyKLinePage, fill_volume_ratio, normalize_zero, round_ties_even,
    },
};

pub type KLineBar = DailyBar;
pub type KLinePage = DailyKLinePage;

pub const MAX_DEEP_BARS: usize = 8000;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum KlinePeriod {
    Min1,
    Min5,
    Min10,
    Min15,
    Min30,
    Min60,
    Min120,
    Day,
    Week,
    Month,
    Quarter,
    HalfYear,
    Year,
}

impl KlinePeriod {
    pub const PRIMARY_TEN: [Self; 10] = [
        Self::Min1,
        Self::Min5,
        Self::Min15,
        Self::Min30,
        Self::Min60,
        Self::Day,
        Self::Week,
        Self::Month,
        Self::Quarter,
        Self::Year,
    ];

    pub const ALL: [Self; 13] = [
        Self::Min1,
        Self::Min5,
        Self::Min10,
        Self::Min15,
        Self::Min30,
        Self::Min60,
        Self::Min120,
        Self::Day,
        Self::Week,
        Self::Month,
        Self::Quarter,
        Self::HalfYear,
        Self::Year,
    ];

    pub fn parse(raw: &str) -> Result<Self, String> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "1" | "1m" | "1min" => Ok(Self::Min1),
            "5" | "5m" | "5min" => Ok(Self::Min5),
            "10" | "10m" | "10min" => Ok(Self::Min10),
            "15" | "15m" | "15min" => Ok(Self::Min15),
            "30" | "30m" | "30min" => Ok(Self::Min30),
            "60" | "60m" | "60min" | "1h" => Ok(Self::Min60),
            "120" | "120m" | "120min" | "2h" => Ok(Self::Min120),
            "101" | "day" | "daily" | "1d" => Ok(Self::Day),
            "102" | "week" | "weekly" | "1w" => Ok(Self::Week),
            "103" | "month" | "monthly" => Ok(Self::Month),
            "104" | "quarter" | "quarterly" => Ok(Self::Quarter),
            "105" | "halfyear" | "semiannual" => Ok(Self::HalfYear),
            "106" | "year" | "yearly" | "1y" => Ok(Self::Year),
            other => Err(format!("不支持的 K 线周期「{other}」。")),
        }
    }

    pub fn code(self) -> &'static str {
        match self {
            Self::Min1 => "1",
            Self::Min5 => "5",
            Self::Min10 => "10",
            Self::Min15 => "15",
            Self::Min30 => "30",
            Self::Min60 => "60",
            Self::Min120 => "120",
            Self::Day => "101",
            Self::Week => "102",
            Self::Month => "103",
            Self::Quarter => "104",
            Self::HalfYear => "105",
            Self::Year => "106",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Min1 => "1分",
            Self::Min5 => "5分",
            Self::Min10 => "10分",
            Self::Min15 => "15分",
            Self::Min30 => "30分",
            Self::Min60 => "60分",
            Self::Min120 => "120分",
            Self::Day => "日K",
            Self::Week => "周K",
            Self::Month => "月K",
            Self::Quarter => "季K",
            Self::HalfYear => "半年",
            Self::Year => "年K",
        }
    }

    pub fn is_minute(self) -> bool {
        matches!(
            self,
            Self::Min1
                | Self::Min5
                | Self::Min10
                | Self::Min15
                | Self::Min30
                | Self::Min60
                | Self::Min120
        )
    }

    pub fn is_daily_like(self) -> bool {
        !self.is_minute()
    }

    pub fn bar_time_format(self) -> &'static str {
        if self.is_minute() { "datetime" } else { "date" }
    }

    /// Initial bar counts matching legacy `INTERVALS` in `kline_constants.ts`.
    pub fn default_initial_limit(self) -> usize {
        match self {
            Self::Min1 => 1000,
            Self::Min5 => 600,
            Self::Min10 => 500,
            Self::Min15 => 500,
            Self::Min30 => 500,
            Self::Min60 => 500,
            Self::Min120 => 400,
            Self::Day => 800,
            Self::Week => 520,
            Self::Month => 240,
            Self::Quarter => 120,
            Self::HalfYear => 80,
            Self::Year => 40,
        }
    }

    /// Native TDX period constant (`types/constants.go` / `tdxKLineTypeFromKlt`).
    pub fn tdx_kline_type(self) -> Option<u16> {
        match self {
            Self::Min1 => Some(8),
            Self::Min5 => Some(0),
            Self::Min15 => Some(1),
            Self::Min30 => Some(2),
            Self::Min60 => Some(3),
            Self::Day => Some(4),
            Self::Week => Some(5),
            Self::Month => Some(6),
            Self::Quarter => Some(10),
            Self::Year => Some(11),
            Self::Min10 | Self::Min120 | Self::HalfYear => None,
        }
    }

    /// Aggregation mapping matching legacy `tdxAggregationParams`:
    /// `10` -> `1m * 10`, `120` -> `60m * 2`, `105` -> `102 * 26`.
    pub fn tdx_aggregation(self) -> Option<(Self, usize)> {
        match self {
            Self::Min10 => Some((Self::Min1, 10)),
            Self::Min120 => Some((Self::Min60, 2)),
            Self::HalfYear => Some((Self::Week, 26)),
            _ => None,
        }
    }

    /// Resolves any period to `(native_tdx_period, aggregation_factor)`.
    pub fn resolve_tdx_plan(self) -> (Self, u16, usize) {
        if let Some((base, factor)) = self.tdx_aggregation() {
            (
                base,
                base.tdx_kline_type().expect("base has native tdx type"),
                factor,
            )
        } else {
            (self, self.tdx_kline_type().expect("native tdx type"), 1)
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KlineCutoff {
    Date(NaiveDate),
    DateTime(NaiveDateTime),
}

impl KlineCutoff {
    pub fn parse(input: &str, period: KlinePeriod) -> Result<Self, String> {
        let trimmed = input.trim();
        if trimmed.is_empty() || !trimmed.is_ascii() {
            return Err(format!(
                "无效的截止时间「{input}」，请使用 YYYY-MM-DD、YYYYMMDD 或 YYYYMMDDHHmmss 格式。"
            ));
        }

        let parsed_dt = parse_datetime_forms(trimmed);
        let parsed_date = parse_date_forms(trimmed);

        if period.is_daily_like() {
            if let Some(date) = parsed_date {
                return Ok(Self::Date(date));
            }
            if let Some(dt) = parsed_dt {
                return Ok(Self::Date(dt.date()));
            }
            return Err(format!(
                "无效的截止日期「{input}」，请使用 YYYY-MM-DD 或 YYYYMMDD 格式。"
            ));
        }

        if let Some(dt) = parsed_dt {
            return Ok(Self::DateTime(dt));
        }
        if let Some(date) = parsed_date {
            let eod = date
                .and_hms_opt(23, 59, 59)
                .ok_or_else(|| format!("无效的截止时间「{input}」。"))?;
            return Ok(Self::DateTime(eod));
        }
        Err(format!(
            "无效的截止时间「{input}」，请使用 YYYY-MM-DD HH:MM 或 YYYYMMDDHHmmss 格式。"
        ))
    }

    pub fn matches_datetime(self, dt: NaiveDateTime) -> bool {
        match self {
            Self::Date(cut) => dt.date() <= cut,
            Self::DateTime(cut) => dt <= cut,
        }
    }

    pub fn matches_date(self, date: NaiveDate) -> bool {
        match self {
            Self::Date(cut) => date <= cut,
            Self::DateTime(cut) => date <= cut.date(),
        }
    }

    pub fn as_date(self) -> NaiveDate {
        match self {
            Self::Date(d) => d,
            Self::DateTime(dt) => dt.date(),
        }
    }

    pub fn eastmoney_end_param(self) -> String {
        match self {
            Self::Date(d) => d.format("%Y%m%d").to_string(),
            Self::DateTime(dt) => dt.format("%Y%m%d%H%M%S").to_string(),
        }
    }
}

fn parse_date_forms(trimmed: &str) -> Option<NaiveDate> {
    if trimmed.len() == 10 {
        return NaiveDate::parse_from_str(trimmed, "%Y-%m-%d").ok();
    }
    if trimmed.len() == 8 && trimmed.bytes().all(|b| b.is_ascii_digit()) {
        return NaiveDate::parse_from_str(trimmed, "%Y%m%d").ok();
    }
    None
}

fn parse_datetime_forms(trimmed: &str) -> Option<NaiveDateTime> {
    if trimmed.len() == 14 && trimmed.bytes().all(|b| b.is_ascii_digit()) {
        return NaiveDateTime::parse_from_str(trimmed, "%Y%m%d%H%M%S").ok();
    }
    if trimmed.len() == 12 && trimmed.bytes().all(|b| b.is_ascii_digit()) {
        return NaiveDateTime::parse_from_str(trimmed, "%Y%m%d%H%M").ok();
    }
    for fmt in [
        "%Y-%m-%d %H:%M",
        "%Y-%m-%d %H:%M:%S",
        "%Y-%m-%dT%H:%M",
        "%Y-%m-%dT%H:%M:%S",
    ] {
        if let Ok(dt) = NaiveDateTime::parse_from_str(trimmed, fmt) {
            return Some(dt);
        }
    }
    None
}

/// Parses a bar timestamp string (`YYYY-MM-DD` or `YYYY-MM-DD HH:MM[:SS]`) into a `NaiveDateTime`.
pub fn parse_bar_timestamp(raw: &str, period: KlinePeriod) -> Option<NaiveDateTime> {
    let trimmed = raw.trim();
    if period.is_daily_like() {
        if let Some(d) = parse_date_forms(trimmed) {
            return d.and_hms_opt(0, 0, 0);
        }
        if let Some(dt) = parse_datetime_forms(trimmed) {
            return dt.date().and_hms_opt(0, 0, 0);
        }
        return None;
    }
    if let Some(dt) = parse_datetime_forms(trimmed) {
        return Some(dt);
    }
    parse_date_forms(trimmed).and_then(|d| d.and_hms_opt(0, 0, 0))
}

pub fn format_bar_time(dt: NaiveDateTime, period: KlinePeriod) -> String {
    if period.is_minute() {
        dt.format("%Y-%m-%d %H:%M").to_string()
    } else {
        dt.date().format("%Y-%m-%d").to_string()
    }
}

/// Computes the next backward pagination cursor from the oldest loaded bar timestamp:
/// - Daily+: `previousCalendarDate` (`YYYY-MM-DD`)
/// - Minute: `oldest - 1 minute` formatted `YYYYMMDDHHmmss`
pub fn next_before_cursor(oldest: NaiveDateTime, period: KlinePeriod) -> Option<String> {
    if period.is_minute() {
        let prev = oldest - Duration::minutes(1);
        Some(prev.format("%Y%m%d%H%M%S").to_string())
    } else {
        oldest
            .date()
            .pred_opt()
            .map(|d| d.format("%Y-%m-%d").to_string())
    }
}

/// Decodes a TDX packed 32-bit bar date/time integer matching locked `gotdx/proto/ex_kline.go`
/// and `gotdx/proto/security_bars.go`.
pub fn decode_tdx_date_num(tdx_period: u16, num: u32) -> Option<NaiveDateTime> {
    if tdx_period < 4 || tdx_period == 7 || tdx_period == 8 {
        let zip = num & 0xFFFF;
        let year = i32::try_from((zip >> 11) + 2004).ok()?;
        let month_day = zip & 0x7FF;
        let month = month_day / 100;
        let day = month_day % 100;
        let mins = num >> 16;
        let hour = mins / 60;
        let minute = mins % 60;
        if !(1990..=2100).contains(&year) || hour >= 24 || minute >= 60 {
            return None;
        }
        NaiveDate::from_ymd_opt(year, month, day)?.and_hms_opt(hour, minute, 0)
    } else {
        let year = i32::try_from(num / 10_000).ok()?;
        let month = (num % 10_000) / 100;
        let day = num % 100;
        if !(1990..=2100).contains(&year) {
            return None;
        }
        NaiveDate::from_ymd_opt(year, month, day)?.and_hms_opt(0, 0, 0)
    }
}

/// Aggregates every `n` consecutive ascending bars into one synthesized bar,
/// matching legacy `AggregateKLineEveryN` (`10m = 1m * 10`, `120m = 60m * 2`, `105 = 102 * 26`).
pub fn aggregate_bars_every_n(bars: &[DailyBar], n: usize, price_decimals: u8) -> Vec<DailyBar> {
    if n < 2 || bars.is_empty() {
        return bars.to_vec();
    }
    let mut out = Vec::with_capacity(bars.len() / n + 1);
    let mut prev_close: Option<f64> = None;

    for chunk in bars.chunks(n) {
        let first = &chunk[0];
        let last = &chunk[chunk.len() - 1];

        let mut high = f64::NEG_INFINITY;
        let mut low = f64::INFINITY;
        let mut volume = 0.0;
        let mut amount = 0.0;
        for bar in chunk {
            if bar.high > high {
                high = bar.high;
            }
            if bar.low < low {
                low = bar.low;
            }
            volume += bar.volume.max(0.0);
            amount += bar.amount.max(0.0);
        }
        if !high.is_finite() {
            high = first.high;
        }
        if !low.is_finite() {
            low = first.low;
        }

        let close = round_ties_even(last.close, price_decimals);
        let (change_value, change_percent, amplitude) =
            match prev_close.filter(|price| *price > 0.0) {
                Some(prev) => (
                    Some(round_ties_even(close - prev, price_decimals)),
                    Some(round_ties_even((close - prev) / prev * 100.0, 2)),
                    Some(round_ties_even((high - low) / prev * 100.0, 2)),
                ),
                None => (None, None, None),
            };
        prev_close = Some(close);

        out.push(DailyBar {
            trading_date: last.trading_date.clone(),
            open: round_ties_even(first.open, price_decimals),
            high: round_ties_even(high, price_decimals),
            low: round_ties_even(low, price_decimals),
            close,
            volume: normalize_zero(volume.round_ties_even()),
            amount: round_ties_even(amount, 2),
            turnover_rate: last.turnover_rate,
            change_value,
            change_percent,
            amplitude,
            volume_ratio: None,
        });
    }

    fill_volume_ratio(&mut out);
    out
}

/// Detects whether HK stock prices require 3 decimal places (e.g. sub-dollar or 0.001 tick stocks).
pub fn detect_price_decimals(
    base_decimals: u8,
    market: &str,
    prices: impl Iterator<Item = f64>,
) -> u8 {
    if base_decimals >= 3 {
        return base_decimals;
    }
    if market.eq_ignore_ascii_case("HK") {
        for p in prices {
            if !p.is_finite() {
                continue;
            }
            let scaled = p * 100.0;
            if (scaled - scaled.round()).abs() > 1e-3 {
                return 3;
            }
        }
    }
    base_decimals
}

/// Resolves default & enforced adjust policy per Phase 3B rules:
/// - Minute periods, ETFs, SH/SZ/BJ indices, and GLOBAL indices are locked to `Adjust::None`.
/// - Daily+ A-share / BJ stocks default to `Adjust::Qfq` (user can pick `qfq/hfq/none`).
/// - Daily+ HK / US stocks and CSI indices default to `Adjust::None` (user can request `qfq/hfq/none`).
pub fn resolve_effective_adjust(
    instrument: &Instrument,
    period: KlinePeriod,
    requested: Option<Adjust>,
) -> Adjust {
    if period.is_minute() {
        return Adjust::None;
    }
    if instrument.kind == "etf" {
        return Adjust::None;
    }
    if instrument.kind == "index" && instrument.market != "CSI" {
        return Adjust::None;
    }
    let default_adjust = match instrument.market.as_ref() {
        "SH" | "SZ" | "BJ" => Adjust::Qfq,
        _ => Adjust::None,
    };
    requested.unwrap_or(default_adjust)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bar(day: &str, o: f64, h: f64, l: f64, c: f64, v: f64, a: f64) -> DailyBar {
        DailyBar {
            trading_date: day.into(),
            open: o,
            high: h,
            low: l,
            close: c,
            volume: v,
            amount: a,
            turnover_rate: Some(1.0),
            change_value: None,
            change_percent: None,
            amplitude: None,
            volume_ratio: None,
        }
    }

    #[test]
    fn parses_all_thirteen_periods_and_tdx_mappings() {
        assert_eq!(KlinePeriod::PRIMARY_TEN.len(), 10);
        assert_eq!(KlinePeriod::parse("1").unwrap().tdx_kline_type(), Some(8));
        assert_eq!(KlinePeriod::parse("5").unwrap().tdx_kline_type(), Some(0));
        assert_eq!(KlinePeriod::parse("15").unwrap().tdx_kline_type(), Some(1));
        assert_eq!(KlinePeriod::parse("30").unwrap().tdx_kline_type(), Some(2));
        assert_eq!(KlinePeriod::parse("60").unwrap().tdx_kline_type(), Some(3));
        assert_eq!(KlinePeriod::parse("101").unwrap().tdx_kline_type(), Some(4));
        assert_eq!(KlinePeriod::parse("102").unwrap().tdx_kline_type(), Some(5));
        assert_eq!(KlinePeriod::parse("103").unwrap().tdx_kline_type(), Some(6));
        assert_eq!(
            KlinePeriod::parse("104").unwrap().tdx_kline_type(),
            Some(10)
        );
        assert_eq!(
            KlinePeriod::parse("106").unwrap().tdx_kline_type(),
            Some(11)
        );

        assert_eq!(
            KlinePeriod::parse("10").unwrap().tdx_aggregation(),
            Some((KlinePeriod::Min1, 10))
        );
        assert_eq!(
            KlinePeriod::parse("120").unwrap().tdx_aggregation(),
            Some((KlinePeriod::Min60, 2))
        );
        assert_eq!(
            KlinePeriod::parse("105").unwrap().tdx_aggregation(),
            Some((KlinePeriod::Week, 26))
        );
        assert!(KlinePeriod::parse("999").is_err());
    }

    #[test]
    fn computes_daily_and_minute_cutoffs_and_cursors() {
        let day_cut = KlineCutoff::parse("2026-11-27", KlinePeriod::Day).unwrap();
        assert_eq!(day_cut.eastmoney_end_param(), "20261127");

        let min_cut = KlineCutoff::parse("20261127143000", KlinePeriod::Min5).unwrap();
        assert_eq!(min_cut.eastmoney_end_param(), "20261127143000");

        let dt = NaiveDate::from_ymd_opt(2026, 11, 27)
            .unwrap()
            .and_hms_opt(13, 35, 0)
            .unwrap();
        assert_eq!(
            next_before_cursor(dt, KlinePeriod::Min5).as_deref(),
            Some("20261127133400")
        );
        assert_eq!(
            next_before_cursor(dt, KlinePeriod::Day).as_deref(),
            Some("2026-11-26")
        );

        // Midnight rollback crosses cleanly to previous day 23:59:00
        let midnight = NaiveDate::from_ymd_opt(2026, 11, 27)
            .unwrap()
            .and_hms_opt(0, 0, 0)
            .unwrap();
        assert_eq!(
            next_before_cursor(midnight, KlinePeriod::Min1).as_deref(),
            Some("20261126235900")
        );
    }

    #[test]
    fn decodes_tdx_packed_minute_and_daily_timestamps() {
        // 2026-11-27 16:00 -> year=22 (2026-2004), month_day=1127, zip=(22<<11)|1127, mins=960
        let zip: u32 = ((2026 - 2004) << 11) | (11 * 100 + 27);
        let packed: u32 = (960 << 16) | zip;
        let dt = decode_tdx_date_num(0, packed).unwrap();
        assert_eq!(format_bar_time(dt, KlinePeriod::Min5), "2026-11-27 16:00");

        let daily = decode_tdx_date_num(4, 20261127).unwrap();
        assert_eq!(format_bar_time(daily, KlinePeriod::Day), "2026-11-27");
        assert!(decode_tdx_date_num(4, 20260230).is_none());
    }

    #[test]
    fn aggregates_bars_every_n_matching_legacy_ohlcv_semantics() {
        let input = vec![
            bar("2026-11-27 09:31", 10.0, 10.5, 9.9, 10.2, 100.0, 1010.0),
            bar("2026-11-27 09:32", 10.2, 10.8, 10.1, 10.6, 200.0, 2100.0),
            bar("2026-11-27 09:33", 10.6, 10.7, 10.0, 10.1, 150.0, 1530.0),
            bar("2026-11-27 09:34", 10.1, 11.0, 10.1, 10.9, 300.0, 3200.0),
            bar("2026-11-27 09:35", 10.9, 11.2, 10.8, 11.1, 50.0, 550.0),
        ];
        let agg = aggregate_bars_every_n(&input, 2, 2);
        assert_eq!(agg.len(), 3);
        assert_eq!(agg[0].trading_date, "2026-11-27 09:32");
        assert_eq!(
            (agg[0].open, agg[0].high, agg[0].low, agg[0].close),
            (10.0, 10.8, 9.9, 10.6)
        );
        assert_eq!((agg[0].volume, agg[0].amount), (300.0, 3110.0));
        assert_eq!(agg[0].change_value, None);

        assert_eq!(agg[1].trading_date, "2026-11-27 09:34");
        assert_eq!(
            (agg[1].open, agg[1].high, agg[1].low, agg[1].close),
            (10.6, 11.0, 10.0, 10.9)
        );
        assert_eq!((agg[1].volume, agg[1].amount), (450.0, 4730.0));
        assert_eq!(agg[1].change_value, Some(0.3));

        // Trailing partial chunk preserved
        assert_eq!(agg[2].trading_date, "2026-11-27 09:35");
        assert_eq!(agg[2].volume, 50.0);
    }

    #[test]
    fn enforces_adjust_policy_across_markets_kinds_and_periods() {
        let a_stock = Instrument::lookup("002241.SZ").unwrap();
        let bj_stock = Instrument::lookup("920799.BJ").unwrap();
        let hk_stock = Instrument::lookup("00700.HK").unwrap();
        let us_stock = Instrument::lookup("AAPL.US").unwrap();
        let sh_idx = Instrument::lookup("000001.SH").unwrap();
        let csi_idx = Instrument::lookup("930599.CSI").unwrap();
        let global_idx = Instrument::lookup("100.NDX").unwrap();
        let etf = Instrument::lookup("510300.SH").unwrap();

        assert_eq!(
            resolve_effective_adjust(&a_stock, KlinePeriod::Day, None),
            Adjust::Qfq
        );
        assert_eq!(
            resolve_effective_adjust(&a_stock, KlinePeriod::Day, Some(Adjust::Hfq)),
            Adjust::Hfq
        );
        assert_eq!(
            resolve_effective_adjust(&a_stock, KlinePeriod::Min5, Some(Adjust::Qfq)),
            Adjust::None
        );
        assert_eq!(
            resolve_effective_adjust(&bj_stock, KlinePeriod::Week, None),
            Adjust::Qfq
        );

        assert_eq!(
            resolve_effective_adjust(&hk_stock, KlinePeriod::Day, None),
            Adjust::None
        );
        assert_eq!(
            resolve_effective_adjust(&hk_stock, KlinePeriod::Day, Some(Adjust::Qfq)),
            Adjust::Qfq
        );
        assert_eq!(
            resolve_effective_adjust(&us_stock, KlinePeriod::Day, None),
            Adjust::None
        );
        assert_eq!(
            resolve_effective_adjust(&csi_idx, KlinePeriod::Day, None),
            Adjust::None
        );
        assert_eq!(
            resolve_effective_adjust(&csi_idx, KlinePeriod::Day, Some(Adjust::Qfq)),
            Adjust::Qfq
        );

        assert_eq!(
            resolve_effective_adjust(&sh_idx, KlinePeriod::Day, Some(Adjust::Qfq)),
            Adjust::None
        );
        assert_eq!(
            resolve_effective_adjust(&global_idx, KlinePeriod::Day, Some(Adjust::Qfq)),
            Adjust::None
        );
        assert_eq!(
            resolve_effective_adjust(&etf, KlinePeriod::Day, Some(Adjust::Qfq)),
            Adjust::None
        );
    }
}
