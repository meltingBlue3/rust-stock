use std::collections::{BTreeMap, HashSet};

use chrono::{DateTime, Datelike, NaiveDate, Utc};
use chrono_tz::Asia::Shanghai;
use reqwest::Client;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::task::JoinSet;

use crate::{
    eastmoney,
    fund::{exchange_instrument, json_number, response_text, validated_code},
    kline::KlinePeriod,
    sina_kline,
    tdx_mac::{Adjust, DailyKLinePage},
    tencent_kline,
};

const NAV_PAGE_SIZE: usize = 20;
const NAV_PARALLEL_PAGES: usize = 4;
const NAV_URL: &str = "https://api.fund.eastmoney.com/f10/lsjz";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub(crate) enum FundPeriod {
    #[serde(rename = "101")]
    Day,
    #[serde(rename = "102")]
    Week,
    #[serde(rename = "103")]
    Month,
}

impl FundPeriod {
    fn group(self, date: NaiveDate) -> (i32, u32) {
        match self {
            Self::Day => (date.year(), date.ordinal()),
            Self::Week => (date.iso_week().year(), date.iso_week().week()),
            Self::Month => (date.year(), date.month()),
        }
    }

    fn expected_rows(self) -> usize {
        match self {
            Self::Day => 1,
            Self::Week => 5,
            Self::Month => 22,
        }
    }
}

impl From<FundPeriod> for KlinePeriod {
    fn from(period: FundPeriod) -> Self {
        match period {
            FundPeriod::Day => Self::Day,
            FundPeriod::Week => Self::Week,
            FundPeriod::Month => Self::Month,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum NavSource {
    Lsjz,
    Pingzhongdata,
}

impl NavSource {
    fn id(self) -> &'static str {
        match self {
            Self::Lsjz => "eastmoney-nav",
            Self::Pingzhongdata => "pingzhongdata",
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Lsjz => "东方财富 · /f10/lsjz",
            Self::Pingzhongdata => "东方财富 · pingzhongdata",
        }
    }
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct NavRow {
    pub(crate) date: NaiveDate,
    unit_nav: f64,
    accumulated_nav: Option<f64>,
    daily_growth: Option<f64>,
}

struct NavData {
    source: NavSource,
    rows: BTreeMap<NaiveDate, NavRow>,
}

struct LsjzPage {
    total: usize,
    rows: BTreeMap<NaiveDate, NavRow>,
}

fn positive(value: &Value) -> Option<f64> {
    json_number(value).filter(|value| *value > 0.0)
}

fn parse_lsjz(body: &str, end: Option<NaiveDate>) -> Result<LsjzPage, String> {
    let data: Value = serde_json::from_str(body).map_err(|e| e.to_string())?;
    if data["ErrCode"].as_i64() != Some(0) {
        return Err("历史净值接口返回错误。".into());
    }
    let values = &data["Data"];
    if values["SYType"]
        .as_str()
        .is_some_and(|kind| kind.contains("收益"))
    {
        return Err("此基金公布的是每万份收益，暂无单位净值序列。".into());
    }
    let rows = values["LSJZList"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|row| {
            let date = NaiveDate::parse_from_str(row["FSRQ"].as_str()?, "%Y-%m-%d").ok()?;
            if end.is_some_and(|end| date > end) {
                return None;
            }
            Some((
                date,
                NavRow {
                    date,
                    unit_nav: positive(&row["DWJZ"])?,
                    accumulated_nav: positive(&row["LJJZ"]),
                    daily_growth: json_number(&row["JZZZL"]),
                },
            ))
        })
        .collect::<BTreeMap<_, _>>();
    let total = data["TotalCount"]
        .as_u64()
        .and_then(|v| usize::try_from(v).ok())
        .unwrap_or(rows.len());
    Ok(LsjzPage { total, rows })
}

async fn lsjz_page(
    client: &Client,
    code: &str,
    end: Option<NaiveDate>,
    page: usize,
) -> Result<LsjzPage, String> {
    let referer = format!("https://fundf10.eastmoney.com/jjjz_{code}.html");
    let body = response_text(
        client.get(NAV_URL).query(&[
            ("fundCode", code),
            ("pageIndex", &page.to_string()),
            ("pageSize", &NAV_PAGE_SIZE.to_string()),
            ("startDate", ""),
            (
                "endDate",
                &end.map(|date| date.to_string()).unwrap_or_default(),
            ),
            ("_", &Utc::now().timestamp_millis().to_string()),
        ]),
        &referer,
    )
    .await?;
    parse_lsjz(&body, end)
}

fn group_count(rows: &BTreeMap<NaiveDate, NavRow>, period: FundPeriod) -> usize {
    rows.keys()
        .map(|date| period.group(*date))
        .collect::<HashSet<_>>()
        .len()
}

async fn fetch_lsjz(
    client: &Client,
    code: &str,
    end: Option<NaiveDate>,
    period: FundPeriod,
    groups: usize,
) -> Result<BTreeMap<NaiveDate, NavRow>, String> {
    let LsjzPage { total, mut rows } = lsjz_page(client, code, end, 1).await?;
    if rows.is_empty() && total > 0 {
        return Err("历史净值接口没有可用的单位净值。".into());
    }
    let last_page = total.div_ceil(NAV_PAGE_SIZE);
    let mut next_page = 2;
    // One additional group verifies that the oldest retained week/month is complete.
    let goal = groups + usize::from(period != FundPeriod::Day);
    while next_page <= last_page {
        let current = group_count(&rows, period);
        if current >= goal {
            break;
        }
        let remaining = (goal - current) * period.expected_rows();
        let batch_size = remaining
            .div_ceil(NAV_PAGE_SIZE)
            .clamp(1, NAV_PARALLEL_PAGES);
        let batch_end = (next_page + batch_size - 1).min(last_page);
        let mut batch = JoinSet::new();
        for page in next_page..=batch_end {
            let (client, code) = (client.clone(), code.to_owned());
            batch.spawn(async move { lsjz_page(&client, &code, end, page).await });
        }
        let previous_count = rows.len();
        while let Some(page) = batch.join_next().await {
            let page = page.map_err(|error| error.to_string())??;
            if page.rows.is_empty() {
                return Err("历史净值分页返回空数据。".into());
            }
            rows.extend(page.rows);
        }
        if rows.len() == previous_count {
            return Err("历史净值分页没有返回更早的数据。".into());
        }
        next_page = batch_end + 1;
    }
    Ok(rows)
}

fn script_value(body: &str, name: &str) -> Option<Value> {
    let (_, assignment) = body.split_once(&format!("var {name}"))?;
    let value = assignment.trim_start().strip_prefix('=')?;
    Value::deserialize(&mut serde_json::Deserializer::from_str(value)).ok()
}

fn shanghai_date(timestamp: &Value) -> Option<NaiveDate> {
    Some(
        DateTime::from_timestamp_millis(timestamp.as_i64()?)?
            .with_timezone(&Shanghai)
            .date_naive(),
    )
}

fn parse_pingzhongdata(
    body: &str,
    code: &str,
    end: Option<NaiveDate>,
) -> Result<BTreeMap<NaiveDate, NavRow>, String> {
    if script_value(body, "fS_code")
        .as_ref()
        .and_then(Value::as_str)
        != Some(code)
    {
        return Err("净值档案的基金代码不匹配。".into());
    }
    if script_value(body, "ishb").and_then(|value| value.as_bool()) == Some(true) {
        return Err("此基金公布的是每万份收益，暂无单位净值序列。".into());
    }
    let cumulative = script_value(body, "Data_ACWorthTrend")
        .and_then(|value| {
            value.as_array().map(|rows| {
                rows.iter()
                    .filter_map(|row| Some((shanghai_date(&row[0])?, positive(&row[1])?)))
                    .collect::<BTreeMap<_, _>>()
            })
        })
        .unwrap_or_default();
    let trend = script_value(body, "Data_netWorthTrend").ok_or("缺少单位净值序列。")?;
    let trend = trend.as_array().ok_or("单位净值序列格式错误。")?;
    let rows = trend
        .iter()
        .filter_map(|row| {
            let (timestamp, value, growth) = if row.is_array() {
                (&row[0], &row[1], &row[2])
            } else {
                (&row["x"], &row["y"], &row["equityReturn"])
            };
            let date = shanghai_date(timestamp)?;
            if end.is_some_and(|end| date > end) {
                return None;
            }
            Some((
                date,
                NavRow {
                    date,
                    unit_nav: positive(value)?,
                    accumulated_nav: cumulative.get(&date).copied(),
                    daily_growth: json_number(growth),
                },
            ))
        })
        .collect();
    Ok(rows)
}

// Official NAV is a terminal data path, even when called with an exchange fund code.
async fn fetch_official_nav_direct(
    client: &Client,
    code: &str,
    end: Option<NaiveDate>,
    period: FundPeriod,
    groups: usize,
) -> Result<NavData, String> {
    let lsjz_error = match fetch_lsjz(client, code, end, period, groups).await {
        Ok(rows) if !rows.is_empty() => {
            return Ok(NavData {
                source: NavSource::Lsjz,
                rows,
            });
        }
        Ok(_) => "此区间没有公布净值。".into(),
        Err(error) => error,
    };
    let referer = format!("https://fund.eastmoney.com/{code}.html");
    let body = response_text(
        client.get(format!(
            "https://fund.eastmoney.com/pingzhongdata/{code}.js"
        )),
        &referer,
    )
    .await
    .and_then(|body| parse_pingzhongdata(&body, code, end))
    .map_err(|error| {
        format!("历史净值不可用（/f10/lsjz：{lsjz_error}；pingzhongdata：{error}）。")
    })?;
    Ok(NavData {
        source: NavSource::Pingzhongdata,
        rows: body,
    })
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct HistoryPage {
    pub rows: Vec<NavRow>,
    pub source_label: &'static str,
    next_before: Option<NaiveDate>,
}

pub(crate) async fn history(
    client: &Client,
    code: &str,
    before: Option<NaiveDate>,
    limit: usize,
) -> Result<HistoryPage, String> {
    let code = validated_code(code)?;
    let limit = limit.clamp(1, 40);
    let end = before
        .map(|date| date.pred_opt().ok_or("历史净值日期无效。"))
        .transpose()?;
    let data = fetch_official_nav_direct(client, code, end, FundPeriod::Day, limit + 1).await?;
    let has_more = data.rows.len() > limit;
    let rows: Vec<_> = data.rows.into_values().rev().take(limit).collect();
    let next_before = rows.last().filter(|_| has_more).map(|row| row.date);
    Ok(HistoryPage {
        rows,
        source_label: data.source.label(),
        next_before,
    })
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct NavBar {
    date: NaiveDate,
    open: f64,
    high: f64,
    low: f64,
    close: f64,
    accumulated_nav: Option<f64>,
}

fn aggregate_nav(
    rows: BTreeMap<NaiveDate, NavRow>,
    period: FundPeriod,
    limit: usize,
) -> Vec<NavBar> {
    let mut groups: BTreeMap<_, NavBar> = BTreeMap::new();
    for row in rows.into_values() {
        groups
            .entry(period.group(row.date))
            .and_modify(|bar| {
                bar.date = row.date;
                bar.high = bar.high.max(row.unit_nav);
                bar.low = bar.low.min(row.unit_nav);
                bar.close = row.unit_nav;
                bar.accumulated_nav = row.accumulated_nav;
            })
            .or_insert(NavBar {
                date: row.date,
                open: row.unit_nav,
                high: row.unit_nav,
                low: row.unit_nav,
                close: row.unit_nav,
                accumulated_nav: row.accumulated_nav,
            });
    }
    let skip = groups.len().saturating_sub(limit);
    groups.into_values().skip(skip).collect()
}

#[derive(Clone, Copy, Debug)]
enum ExchangeSource {
    Sina,
    Eastmoney,
    Tencent,
}

impl ExchangeSource {
    fn requested_adjust(self) -> Adjust {
        match self {
            // The legacy fund page requests fqt=1 on the Eastmoney fallback.
            Self::Eastmoney => Adjust::Qfq,
            Self::Sina | Self::Tencent => Adjust::None,
        }
    }

    fn names(self) -> (&'static str, &'static str) {
        match self {
            Self::Sina => ("sina(场内)", "新浪财经 · 场内行情"),
            Self::Eastmoney => ("eastmoney(场内)", "东方财富 · 场内行情"),
            Self::Tencent => ("tencent(场内)", "腾讯财经 · 场内行情"),
        }
    }
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct FundSeries {
    code: String,
    period: FundPeriod,
    source: &'static str,
    source_label: &'static str,
    synthetic: bool,
    exchange: Option<DailyKLinePage>,
    nav: Vec<NavBar>,
}

async fn route_series<E, N>(
    code: &str,
    period: FundPeriod,
    limit: usize,
    on_exchange: bool,
    fetch_exchange: impl Fn(ExchangeSource, Adjust) -> E,
    fetch_nav: impl FnOnce() -> N,
) -> Result<FundSeries, String>
where
    E: Future<Output = Result<DailyKLinePage, String>>,
    N: Future<Output = Result<NavData, String>>,
{
    let mut exchange_errors = Vec::new();
    if on_exchange {
        for source in [
            ExchangeSource::Sina,
            ExchangeSource::Eastmoney,
            ExchangeSource::Tencent,
        ] {
            let (id, label) = source.names();
            match fetch_exchange(source, source.requested_adjust()).await {
                Ok(mut page) => {
                    page.bars.retain(|bar| {
                        [bar.open, bar.high, bar.low, bar.close]
                            .into_iter()
                            .all(|value| value.is_finite() && value > 0.0)
                    });
                    if !page.bars.is_empty() {
                        return Ok(FundSeries {
                            code: code.into(),
                            period,
                            source: id,
                            source_label: label,
                            synthetic: false,
                            exchange: Some(page),
                            nav: Vec::new(),
                        });
                    }
                    exchange_errors.push(format!("{label}：无有效价格"));
                }
                Err(error) => exchange_errors.push(format!("{label}：{error}")),
            }
        }
    }
    let nav = fetch_nav()
        .await
        .and_then(|nav| {
            if nav.rows.is_empty() {
                Err("此区间没有公布净值。".into())
            } else {
                Ok(nav)
            }
        })
        .map_err(|error| {
            if exchange_errors.is_empty() {
                error
            } else {
                format!("{}；净值兜底：{error}", exchange_errors.join("；"))
            }
        })?;
    Ok(FundSeries {
        code: code.into(),
        period,
        source: if on_exchange {
            "eastmoney-nav(净值合成)"
        } else {
            nav.source.id()
        },
        source_label: nav.source.label(),
        synthetic: on_exchange || period != FundPeriod::Day,
        exchange: None,
        nav: aggregate_nav(nav.rows, period, limit),
    })
}

pub(crate) async fn series(
    client: &Client,
    code: &str,
    period: FundPeriod,
    limit: usize,
) -> Result<FundSeries, String> {
    let code = validated_code(code)?;
    let limit = limit.clamp(
        1,
        match period {
            FundPeriod::Day => 240,
            FundPeriod::Week => 52,
            FundPeriod::Month => 24,
        },
    );
    let exchange = exchange_instrument(code);
    route_series(
        code,
        period,
        limit,
        exchange.is_some(),
        |source, adjust| {
            let exchange = exchange.as_ref();
            async move {
                let instrument = exchange.ok_or("该基金无场内标的。")?;
                let period = period.into();
                match source {
                    ExchangeSource::Sina => {
                        sina_kline::fetch_kline(client, instrument, period, limit, None, adjust)
                            .await
                            .map_err(|e| e.to_string())
                    }
                    ExchangeSource::Eastmoney => {
                        eastmoney::fetch_kline(client, instrument, period, limit, None, adjust)
                            .await
                            .map_err(|e| e.to_string())
                    }
                    ExchangeSource::Tencent => {
                        tencent_kline::fetch_kline(client, instrument, period, limit, None, adjust)
                            .await
                            .map_err(|e| e.to_string())
                    }
                }
            }
        },
        || fetch_official_nav_direct(client, code, None, period, limit),
    )
    .await
}

#[cfg(test)]
mod tests {
    use std::{cell::RefCell, future::ready};

    use super::*;

    const OTC_NAV: &str = include_str!("../tests/fixtures/fund-nav-110011.json");
    const ETF_NAV: &str = include_str!("../tests/fixtures/fund-nav-510300.json");
    const ARCHIVE: &str = include_str!("../tests/fixtures/fund-pingzhongdata-110011.js");

    #[test]
    fn replays_dated_published_unit_and_accumulated_nav() {
        let page = parse_lsjz(OTC_NAV, None).unwrap();
        let (_, latest) = page.rows.last_key_value().unwrap();
        assert_eq!(latest.date.to_string(), "2026-11-27");
        assert_eq!(latest.unit_nav, 4.002);
        assert_eq!(latest.accumulated_nav, Some(5.792));
        assert_eq!(latest.daily_growth, Some(0.35));
        assert_eq!(
            parse_lsjz(OTC_NAV, latest.date.pred_opt())
                .unwrap()
                .rows
                .len(),
            1
        );
        let from_archive = parse_pingzhongdata(ARCHIVE, "110011", None).unwrap();
        assert_eq!(from_archive[&latest.date].unit_nav, latest.unit_nav);
        assert_eq!(
            from_archive[&latest.date].accumulated_nav,
            latest.accumulated_nav
        );
        assert!(parse_pingzhongdata(ARCHIVE, "510300", None).is_err());
        let money_fund = r#"{"ErrCode":0,"Data":{"SYType":"每万份收益","LSJZList":[{"FSRQ":"2026-11-27","DWJZ":"0.1234"}]}}"#;
        assert!(parse_lsjz(money_fund, None).is_err());
        let accumulated_only =
            r#"var fS_code = "110011"; var Data_ACWorthTrend = [[1795708800000,5.792]];"#;
        assert!(parse_pingzhongdata(accumulated_only, "110011", None).is_err());
    }

    #[test]
    fn aggregates_in_calendar_order_across_the_iso_year_boundary() {
        let response = r#"{"ErrCode":0,"Data":{"LSJZList":[
            {"FSRQ":"2026-02-02","DWJZ":"2.0000"},
            {"FSRQ":"2026-01-02","DWJZ":"1.1000","LJJZ":"2.1000"},
            {"FSRQ":"2025-12-31","DWJZ":"0.8000"},
            {"FSRQ":"2025-12-29","DWJZ":"1.0000"}
        ]}}"#;
        let rows = parse_lsjz(response, None).unwrap().rows;
        let weeks = aggregate_nav(rows.clone(), FundPeriod::Week, 4);
        assert_eq!(weeks.len(), 2);
        let week = &weeks[0];
        assert_eq!(week.date.to_string(), "2026-01-02");
        assert_eq!(
            (week.open, week.high, week.low, week.close),
            (1.0, 1.1, 0.8, 1.1)
        );
        assert_eq!(week.accumulated_nav, Some(2.1));
        let months = aggregate_nav(rows, FundPeriod::Month, 2);
        assert_eq!(months.len(), 2);
        assert_eq!(months[0].date.to_string(), "2026-01-02");
        assert_eq!(months[1].date.to_string(), "2026-02-02");
    }

    #[tokio::test]
    async fn all_failed_exchange_sources_read_official_nav_once_and_never_reenter() {
        for nav_available in [true, false] {
            let calls = RefCell::new(Vec::new());
            let result = route_series(
                "510300",
                FundPeriod::Day,
                10,
                true,
                |source, adjust| {
                    if matches!(source, ExchangeSource::Eastmoney) {
                        assert_eq!(eastmoney::fqt_from_adjust(adjust), "1");
                    }
                    calls.borrow_mut().push(source.names().0);
                    ready(Err("offline".into()))
                },
                || {
                    calls.borrow_mut().push("direct-nav");
                    ready(if nav_available {
                        Ok(NavData {
                            source: NavSource::Lsjz,
                            rows: parse_lsjz(ETF_NAV, None).unwrap().rows,
                        })
                    } else {
                        Err("NAV offline".into())
                    })
                },
            )
            .await;
            assert_eq!(
                calls.into_inner(),
                [
                    "sina(场内)",
                    "eastmoney(场内)",
                    "tencent(场内)",
                    "direct-nav"
                ]
            );
            if nav_available {
                let data = result.unwrap();
                assert!(data.exchange.is_none());
                assert!(data.synthetic);
                assert_eq!(data.source, "eastmoney-nav(净值合成)");
                assert_eq!(data.nav[1].close, 4.1397);
            } else {
                assert!(result.unwrap_err().contains("NAV offline"));
            }
        }
    }

    #[tokio::test]
    async fn off_exchange_daily_and_aggregated_nav_never_probe_exchange() {
        for (period, synthetic) in [
            (FundPeriod::Day, false),
            (FundPeriod::Week, true),
            (FundPeriod::Month, true),
        ] {
            let data = route_series(
                "110011",
                period,
                10,
                false,
                |_, _| -> std::future::Ready<Result<DailyKLinePage, String>> {
                    panic!("off-exchange fund reached exchange route")
                },
                || {
                    ready(Ok(NavData {
                        source: NavSource::Pingzhongdata,
                        rows: parse_pingzhongdata(ARCHIVE, "110011", None).unwrap(),
                    }))
                },
            )
            .await
            .unwrap();
            assert_eq!(data.synthetic, synthetic);
            assert_eq!(data.source, "pingzhongdata");
            assert!(data.exchange.is_none());
            assert_eq!(data.nav.last().unwrap().close, 4.002);
        }
    }

    #[tokio::test]
    #[ignore = "makes read-only Eastmoney and exchange K-line requests"]
    async fn live_fund_series_and_nav_pagination() {
        let client = crate::fund::client().unwrap();
        let (etf, week, month, history_result) = tokio::join!(
            series(&client, "510300", FundPeriod::Day, 20),
            series(&client, "110011", FundPeriod::Week, 20),
            series(&client, "110011", FundPeriod::Month, 12),
            history(&client, "110011", None, 15),
        );
        let (etf, week, month) = (etf.unwrap(), week.unwrap(), month.unwrap());
        assert!(week.synthetic && month.synthetic);
        assert_eq!(week.nav.len(), 20);
        assert_eq!(month.nav.len(), 12);
        let latest = history_result.unwrap();
        let next = history(&client, "110011", latest.next_before, 15)
            .await
            .unwrap();
        assert!(latest.rows.last().unwrap().date > next.rows.first().unwrap().date);
        for page in [etf, week, month] {
            let count = page
                .exchange
                .as_ref()
                .map(|ex| ex.bars.len())
                .unwrap_or(page.nav.len());
            println!(
                "{} {:?}: {} / {} ({} bars), synthetic={}",
                page.code, page.period, page.source, page.source_label, count, page.synthetic
            );
        }
        println!(
            "110011 NAV pages: {}..{} then {}..{}",
            latest.rows[0].date,
            latest.rows.last().unwrap().date,
            next.rows[0].date,
            next.rows.last().unwrap().date
        );
    }
}
