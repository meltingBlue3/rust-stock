use std::{
    collections::{BTreeMap, HashSet},
    time::Duration,
};

use anyhow::{Context, Result, bail, ensure};
use reqwest::{Client, header::REFERER};
use rusqlite::{Connection, TransactionBehavior, params, params_from_iter};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::Value;

use crate::instrument::Instrument;

const EASTMONEY_RANK: &str = "https://data.eastmoney.com/dataapi/bkzj/getbkzj";
const SINA: &str =
    "https://vip.stock.finance.sina.com.cn/quotes_service/api/json_v2.php/MoneyFlow.";
const SINA_REFERER: &str = "https://finance.sina.com.cn/";

pub(crate) fn client() -> reqwest::Result<Client> {
    Client::builder()
        .user_agent("Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36")
        .timeout(Duration::from_secs(10))
        .gzip(true)
        .build()
}

pub(crate) async fn response_bytes(request: reqwest::RequestBuilder) -> Result<Vec<u8>> {
    Ok(request
        .send()
        .await?
        .error_for_status()?
        .bytes()
        .await?
        .to_vec())
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum BoardType {
    Industry,
    Concept,
}

impl BoardType {
    fn key(self) -> &'static str {
        match self {
            Self::Industry => "industry",
            Self::Concept => "concept",
        }
    }

    fn query_code(self) -> &'static str {
        match self {
            Self::Industry => "m:90+s:4",
            Self::Concept => "m:90+t:3",
        }
    }
}

#[derive(Deserialize)]
struct EastmoneyResponse<T> {
    rc: i32,
    data: Option<EastmoneyPage<T>>,
}

#[derive(Deserialize)]
struct EastmoneyPage<T> {
    total: usize,
    diff: Option<EastmoneyRows<T>>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum EastmoneyRows<T> {
    Array(Vec<T>),
    Indexed(BTreeMap<String, T>),
}

fn eastmoney_page<T: DeserializeOwned>(bytes: &[u8]) -> Result<(usize, Vec<T>)> {
    let response: EastmoneyResponse<T> = serde_json::from_slice(bytes)?;
    ensure!(response.rc == 0, "东财返回错误 {}", response.rc);
    let page = response.data.context("东财未返回行情数据")?;
    let rows = match page.diff {
        Some(EastmoneyRows::Array(rows)) => rows,
        Some(EastmoneyRows::Indexed(rows)) => rows.into_values().collect(),
        None => Vec::new(),
    };
    Ok((page.total, rows))
}

fn number<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<Option<f64>, D::Error> {
    let value = Value::deserialize(deserializer)?;
    Ok(value
        .as_f64()
        .or_else(|| value.as_str()?.parse().ok())
        .filter(|n| n.is_finite()))
}

#[derive(Deserialize)]
struct SectorRaw {
    f12: String,
    f14: String,
    #[serde(default, deserialize_with = "number")]
    f62: Option<f64>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SectorFlow {
    bk_code: String,
    bk_name: String,
    net_inflow_yuan: f64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SectorRank {
    pub(crate) trade_date: String,
    pub(crate) snap_minute: String,
    pub(crate) fetched_at: i64,
    rows: Vec<SectorFlow>,
}

fn board_code(code: &str) -> bool {
    code.strip_prefix("BK")
        .is_some_and(|digits| digits.len() == 4 && digits.bytes().all(|b| b.is_ascii_digit()))
}

fn parse_sectors(bytes: &[u8]) -> Result<Vec<SectorFlow>> {
    let (total, rows) = eastmoney_page::<SectorRaw>(bytes)?;
    ensure!(rows.len() >= total, "东财板块排行数据不完整");
    let mut rows: Vec<_> = rows
        .into_iter()
        .filter_map(|row| {
            let net_inflow_yuan = row.f62?;
            board_code(&row.f12).then_some(SectorFlow {
                bk_code: row.f12,
                bk_name: row.f14,
                net_inflow_yuan,
            })
        })
        .collect();
    ensure!(!rows.is_empty(), "东财未返回板块资金流");
    rows.sort_by(|a, b| {
        b.net_inflow_yuan
            .total_cmp(&a.net_inflow_yuan)
            .then(a.bk_code.cmp(&b.bk_code))
    });
    Ok(rows)
}

pub(crate) async fn fetch_sectors(
    client: &Client,
    board_type: BoardType,
) -> Result<Vec<SectorFlow>> {
    let bytes = response_bytes(
        client
            .get(EASTMONEY_RANK)
            .header(REFERER, "https://data.eastmoney.com/")
            .query(&[("key", "f62"), ("code", board_type.query_code())]),
    )
    .await?;
    parse_sectors(&bytes)
}

pub(crate) fn sector_dates(conn: &Connection, board_type: BoardType) -> Result<Vec<String>> {
    let mut query = conn.prepare(
        "SELECT DISTINCT trade_date FROM sector_fund_flow_snapshots
        WHERE board_type = ?1 ORDER BY trade_date DESC",
    )?;
    Ok(query
        .query_map([board_type.key()], |row| row.get(0))?
        .collect::<rusqlite::Result<_>>()?)
}

pub(crate) fn sector_rank(
    conn: &Connection,
    board_type: BoardType,
    trade_date: &str,
) -> Result<Option<SectorRank>> {
    let mut query = conn.prepare(
        "SELECT snap_minute, fetched_at, bk_code, bk_name, net_inflow_yuan
         FROM sector_fund_flow_snapshots
         WHERE board_type = ?1 AND trade_date = ?2 AND snap_minute = (
             SELECT MAX(snap_minute) FROM sector_fund_flow_snapshots
             WHERE board_type = ?1 AND trade_date = ?2)
         ORDER BY net_inflow_yuan DESC, bk_code",
    )?;
    let mut rows = query.query(params![board_type.key(), trade_date])?;
    let Some(first) = rows.next()? else {
        return Ok(None);
    };
    let read_flow = |row: &rusqlite::Row<'_>| {
        Ok::<_, rusqlite::Error>(SectorFlow {
            bk_code: row.get(2)?,
            bk_name: row.get(3)?,
            net_inflow_yuan: row.get(4)?,
        })
    };
    let mut rank = SectorRank {
        trade_date: trade_date.to_owned(),
        snap_minute: first.get(0)?,
        fetched_at: first.get(1)?,
        rows: vec![read_flow(first)?],
    };
    while let Some(row) = rows.next()? {
        rank.rows.push(read_flow(row)?);
    }
    Ok(Some(rank))
}

pub(crate) fn save_sector_rank(
    conn: &mut Connection,
    board_type: BoardType,
    rank: &SectorRank,
    cutoff: &str,
    closing_sample: bool,
) -> Result<()> {
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let minute = if closing_sample {
        let latest: Option<String> = tx.query_row(
            "SELECT MAX(snap_minute) FROM sector_fund_flow_snapshots WHERE board_type = ?1 AND trade_date = ?2",
            params![board_type.key(), rank.trade_date],
            |row| row.get(0),
        )?;
        latest.unwrap_or_default().max(rank.snap_minute.clone())
    } else {
        rank.snap_minute.clone()
    };
    let existing: Option<i64> = tx.query_row(
        "SELECT MAX(fetched_at) FROM sector_fund_flow_snapshots
         WHERE board_type = ?1 AND trade_date = ?2 AND snap_minute = ?3",
        params![board_type.key(), rank.trade_date, minute],
        |row| row.get(0),
    )?;
    if existing.is_some_and(|timestamp| timestamp > rank.fetched_at) {
        return Ok(());
    }
    tx.execute(
        "DELETE FROM sector_fund_flow_snapshots
         WHERE board_type = ?1 AND trade_date = ?2 AND snap_minute = ?3",
        params![board_type.key(), rank.trade_date, minute],
    )?;
    {
        let mut insert = tx.prepare(
            "INSERT INTO sector_fund_flow_snapshots
             (board_type, trade_date, snap_minute, bk_code, bk_name, net_inflow_yuan, fetched_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        )?;
        for row in &rank.rows {
            insert.execute(params![
                board_type.key(),
                rank.trade_date,
                minute,
                row.bk_code,
                row.bk_name,
                row.net_inflow_yuan,
                rank.fetched_at
            ])?;
        }
    }
    tx.execute(
        "DELETE FROM sector_fund_flow_snapshots WHERE board_type = ?1 AND trade_date < ?2",
        params![board_type.key(), cutoff],
    )?;
    tx.commit()?;
    Ok(())
}

impl SectorRank {
    pub(crate) fn new(
        trade_date: String,
        snap_minute: String,
        fetched_at: i64,
        rows: Vec<SectorFlow>,
    ) -> Self {
        Self {
            trade_date,
            snap_minute,
            fetched_at,
            rows,
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SectorPoint {
    snap_minute: String,
    bk_code: String,
    net_inflow_yuan: f64,
}

pub(crate) fn sector_trend(
    conn: &Connection,
    board_type: BoardType,
    date: &str,
    codes: &[String],
) -> Result<Vec<SectorPoint>> {
    ensure!(
        codes.len() <= 12 && codes.iter().all(|code| board_code(code)),
        "板块代码无效或超过 12 个"
    );
    if codes.is_empty() {
        return Ok(Vec::new());
    }
    let placeholders = vec!["?"; codes.len()].join(", ");
    let mut query = conn.prepare(&format!(
        "SELECT snap_minute, bk_code, net_inflow_yuan FROM sector_fund_flow_snapshots
         WHERE board_type = ? AND trade_date = ? AND bk_code IN ({placeholders})
         ORDER BY snap_minute, bk_code",
    ))?;
    let args = [board_type.key(), date]
        .into_iter()
        .chain(codes.iter().map(String::as_str));
    Ok(query
        .query_map(params_from_iter(args), |row| {
            Ok(SectorPoint {
                snap_minute: row.get(0)?,
                bk_code: row.get(1)?,
                net_inflow_yuan: row.get(2)?,
            })
        })?
        .collect::<rusqlite::Result<_>>()?)
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all(serialize = "camelCase"))]
pub(crate) struct ConstituentQuote {
    #[serde(rename(deserialize = "f2"), default, deserialize_with = "number")]
    price: Option<f64>,
    #[serde(rename(deserialize = "f3"), default, deserialize_with = "number")]
    change_percent: Option<f64>,
    #[serde(rename(deserialize = "f4"), default, deserialize_with = "number")]
    change: Option<f64>,
    #[serde(rename(deserialize = "f5"), default, deserialize_with = "number")]
    volume: Option<f64>,
    #[serde(rename(deserialize = "f6"), default, deserialize_with = "number")]
    amount: Option<f64>,
    #[serde(rename(deserialize = "f8"), default, deserialize_with = "number")]
    turnover: Option<f64>,
    #[serde(rename(deserialize = "f10"), default, deserialize_with = "number")]
    volume_ratio: Option<f64>,
    #[serde(rename(deserialize = "f20"), default, deserialize_with = "number")]
    market_cap: Option<f64>,
    #[serde(rename(deserialize = "f21"), default, deserialize_with = "number")]
    float_cap: Option<f64>,
    #[serde(rename(deserialize = "f23"), default, deserialize_with = "number")]
    pe: Option<f64>,
    #[serde(rename(deserialize = "f62"), default, deserialize_with = "number")]
    net_inflow_yuan: Option<f64>,
    #[serde(rename(deserialize = "f184"), default, deserialize_with = "number")]
    net_inflow_percent: Option<f64>,
}

#[derive(Deserialize)]
struct ConstituentRaw {
    f12: String,
    f13: u8,
    f14: String,
    #[serde(flatten)]
    quote: ConstituentQuote,
}

#[derive(Serialize)]
pub(crate) struct Constituent {
    instrument: Instrument,
    #[serde(flatten)]
    quote: ConstituentQuote,
}

impl ConstituentRaw {
    fn into_constituent(self) -> Result<Constituent> {
        let market = match self.f13 {
            1 => "SH",
            0 if self.f12.starts_with(['4', '8']) || self.f12.starts_with("92") => "BJ",
            0 => "SZ",
            other => bail!("东财返回未知成分股市场 {other}"),
        };
        Ok(Constituent {
            instrument: named_instrument(
                Instrument::from_key(market, "stock", &self.f12)
                    .with_context(|| format!("无法识别股票 {market}:{}", self.f12))?,
                self.f14,
            ),
            quote: self.quote,
        })
    }
}

fn named_instrument(mut instrument: Instrument, name: String) -> Instrument {
    if !name.trim().is_empty() {
        instrument.name = name.into();
    }
    instrument
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Constituents {
    source: &'static str,
    fetched_at: i64,
    rows: Vec<Constituent>,
}

async fn fetch_constituent_page(
    client: &Client,
    url: &str,
    code: &str,
    page: usize,
) -> Result<(usize, Vec<ConstituentRaw>)> {
    let bytes = response_bytes(
        client
            .get(url)
            .header(REFERER, "https://quote.eastmoney.com/center/boardlist.html")
            .query(&[
                ("pn", page.to_string().as_str()),
                ("pz", "100"),
                ("po", "1"),
                ("np", "1"),
                ("fltt", "2"),
                ("invt", "2"),
                ("fid", "f62"),
                ("fs", format!("b:{code}").as_str()),
                (
                    "fields",
                    "f12,f13,f14,f2,f3,f4,f5,f6,f8,f10,f20,f21,f23,f62,f184",
                ),
            ]),
    )
    .await?;
    eastmoney_page(&bytes)
}

pub(crate) async fn constituents(client: &Client, code: &str) -> Result<Constituents> {
    fetch_constituents(
        client,
        code,
        [
            "https://push2.eastmoney.com/api/qt/clist/get",
            "https://push2delay.eastmoney.com/api/qt/clist/get",
        ],
    )
    .await
}

async fn fetch_constituents(
    client: &Client,
    code: &str,
    endpoints: [&str; 2],
) -> Result<Constituents> {
    ensure!(board_code(code), "东财板块代码无效");
    let mut rows: Vec<Constituent> = Vec::new();
    let mut seen = HashSet::new();
    let mut expected = 0;
    let mut used_primary = false;
    let mut used_delayed = false;
    for page in 1..=60 {
        let load_page = |url| {
            let seen = &seen;
            async move {
                let (total, raw) = fetch_constituent_page(client, url, code, page).await?;
                let total = expected.max(total);
                let mut page_keys = HashSet::new();
                let mut batch = Vec::new();
                for raw_row in raw {
                    let row = raw_row.into_constituent()?;
                    let key = row.instrument.storage_key();
                    if !seen.contains(&key) && page_keys.insert(key) {
                        batch.push(row);
                    }
                }
                ensure!(
                    !batch.is_empty() || seen.len() >= total,
                    "东财成分股分页不完整（{} / {total}）",
                    seen.len()
                );
                Ok::<_, anyhow::Error>((total, batch, page_keys))
            }
        };
        let (total, batch, page_keys) = match load_page(endpoints[0]).await {
            Ok(batch) => {
                used_primary = true;
                batch
            }
            Err(primary) => {
                let batch = load_page(endpoints[1]).await.with_context(|| {
                    format!("东财成分股第 {page} 页 push2（{primary:#}）与 push2delay 均请求失败")
                })?;
                used_delayed = true;
                batch
            }
        };
        expected = total;
        seen.extend(page_keys);
        rows.extend(batch);
        if rows.len() >= expected {
            rows.sort_by(
                |a, b| match (a.quote.net_inflow_yuan, b.quote.net_inflow_yuan) {
                    (Some(l), Some(r)) => r.total_cmp(&l),
                    _ => b
                        .quote
                        .net_inflow_yuan
                        .is_some()
                        .cmp(&a.quote.net_inflow_yuan.is_some()),
                },
            );
            let source = match (used_primary, used_delayed) {
                (true, true) => "mixed",
                (false, true) => "push2delay",
                _ => "push2",
            };
            return Ok(Constituents {
                source,
                fetched_at: chrono::Utc::now().timestamp(),
                rows,
            });
        }
    }
    bail!("东财成分股超出分页范围")
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum StockSort {
    Netamount,
    Outamount,
    Ratioamount,
    R0Net,
    R0Out,
    R0Ratio,
    R3Net,
    R3Out,
    R3Ratio,
}

impl StockSort {
    fn query_key(&self) -> &'static str {
        match self {
            Self::Netamount => "netamount",
            Self::Outamount => "outamount",
            Self::Ratioamount => "ratioamount",
            Self::R0Net => "r0_net",
            Self::R0Out => "r0_out",
            Self::R0Ratio => "r0_ratio",
            Self::R3Net => "r3_net",
            Self::R3Out => "r3_out",
            Self::R3Ratio => "r3_ratio",
        }
    }
}

#[derive(Deserialize)]
struct SinaRankRaw {
    symbol: String,
    name: String,
    #[serde(default, deserialize_with = "number")]
    trade: Option<f64>,
    #[serde(default, deserialize_with = "number")]
    changeratio: Option<f64>,
    #[serde(default, deserialize_with = "number")]
    turnover: Option<f64>,
    #[serde(default, deserialize_with = "number")]
    netamount: Option<f64>,
    #[serde(default, deserialize_with = "number")]
    outamount: Option<f64>,
    #[serde(default, deserialize_with = "number")]
    ratioamount: Option<f64>,
    #[serde(default, deserialize_with = "number")]
    r0_net: Option<f64>,
    #[serde(default, deserialize_with = "number")]
    r0_out: Option<f64>,
    #[serde(default, deserialize_with = "number")]
    r0_ratio: Option<f64>,
    #[serde(default, deserialize_with = "number")]
    r3_net: Option<f64>,
    #[serde(default, deserialize_with = "number")]
    r3_out: Option<f64>,
    #[serde(default, deserialize_with = "number")]
    r3_ratio: Option<f64>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct StockRankRow {
    instrument: Instrument,
    price: Option<f64>,
    change_percent: Option<f64>,
    turnover_percent: Option<f64>,
    total_net: Option<f64>,
    total_out: Option<f64>,
    total_ratio: Option<f64>,
    main_net: Option<f64>,
    main_out: Option<f64>,
    main_ratio: Option<f64>,
    retail_net: Option<f64>,
    retail_out: Option<f64>,
    retail_ratio: Option<f64>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct StockRank {
    fetched_at: i64,
    rows: Vec<StockRankRow>,
}

impl SinaRankRaw {
    fn into_row(self) -> Result<StockRankRow> {
        let symbol = self.symbol.to_ascii_lowercase();
        let (prefix, code) = symbol.split_at_checked(2).context("新浪股票代码无效")?;
        let market = match prefix {
            "sh" => "SH",
            "sz" => "SZ",
            "bj" => "BJ",
            _ => bail!("新浪返回未知市场 {prefix}"),
        };
        Ok(StockRankRow {
            instrument: named_instrument(
                Instrument::from_key(market, "stock", code)
                    .or_else(|| Instrument::from_key(market, "etf", code))
                    .with_context(|| format!("无法识别新浪标的 {market}:{code}"))?,
                self.name,
            ),
            price: self.trade,
            change_percent: percent(self.changeratio),
            turnover_percent: self.turnover.map(|n| n / 100.),
            total_net: ten_thousands(self.netamount),
            total_out: ten_thousands(self.outamount),
            total_ratio: percent(self.ratioamount),
            main_net: ten_thousands(self.r0_net),
            main_out: ten_thousands(self.r0_out),
            main_ratio: percent(self.r0_ratio),
            retail_net: ten_thousands(self.r3_net),
            retail_out: ten_thousands(self.r3_out),
            retail_ratio: percent(self.r3_ratio),
        })
    }
}

fn ten_thousands(value: Option<f64>) -> Option<f64> {
    value.map(|n| n / 10_000.)
}
fn percent(value: Option<f64>) -> Option<f64> {
    value.map(|n| n * 100.)
}

fn parse_sina<T: DeserializeOwned>(bytes: &[u8]) -> Result<T> {
    let text = match std::str::from_utf8(bytes) {
        Ok(text) => std::borrow::Cow::Borrowed(text),
        Err(_) => encoding_rs::GB18030
            .decode_without_bom_handling_and_without_replacement(bytes)
            .context("新浪响应编码无效")?,
    };
    Ok(serde_json::from_str(text.trim_start_matches('\u{feff}'))?)
}

pub(crate) async fn stock_rank(client: &Client, sort: StockSort) -> Result<StockRank> {
    let bytes = response_bytes(
        client
            .get(format!("{SINA}ssl_bkzj_ssggzj"))
            .header(REFERER, SINA_REFERER)
            .query(&[
                ("page", "1"),
                ("num", "20"),
                ("sort", sort.query_key()),
                ("asc", "0"),
                ("bankuai", ""),
                ("shichang", ""),
            ]),
    )
    .await?;
    let rows = parse_stock_rank(&bytes)?;
    Ok(StockRank {
        fetched_at: chrono::Utc::now().timestamp(),
        rows,
    })
}

fn parse_stock_rank(bytes: &[u8]) -> Result<Vec<StockRankRow>> {
    parse_sina::<Option<Vec<SinaRankRaw>>>(bytes)?
        .unwrap_or_default()
        .into_iter()
        .map(SinaRankRaw::into_row)
        .collect()
}

#[derive(Deserialize)]
struct SinaTrendRaw {
    opendate: chrono::NaiveDate,
    #[serde(default, deserialize_with = "number")]
    netamount: Option<f64>,
    #[serde(default, deserialize_with = "number")]
    r0_net: Option<f64>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct StockTrendPoint {
    date: chrono::NaiveDate,
    total_net: Option<f64>,
    main_net: Option<f64>,
}

fn parse_stock_trend(bytes: &[u8]) -> Result<Vec<StockTrendPoint>> {
    let mut rows = parse_sina::<Option<Vec<SinaTrendRaw>>>(bytes)?.unwrap_or_default();
    rows.sort_by_key(|row| row.opendate);
    rows.dedup_by_key(|row| row.opendate);
    Ok(rows
        .into_iter()
        .map(|row| StockTrendPoint {
            date: row.opendate,
            total_net: ten_thousands(row.netamount),
            main_net: ten_thousands(row.r0_net),
        })
        .collect())
}

pub(crate) async fn stock_trend(client: &Client, input: &str) -> Result<Vec<StockTrendPoint>> {
    let instrument = Instrument::lookup(input).map_err(anyhow::Error::msg)?;
    ensure!(
        matches!(instrument.kind.as_ref(), "stock" | "etf")
            && matches!(instrument.market.as_ref(), "SH" | "SZ" | "BJ"),
        "新浪资金趋势仅支持沪深北股票与场内基金"
    );
    let code = format!(
        "{}{}",
        instrument.market.to_ascii_lowercase(),
        instrument.symbol
    );
    let bytes = response_bytes(
        client
            .get(format!("{SINA}ssl_qsfx_zjlrqs"))
            .header(REFERER, SINA_REFERER)
            .query(&[
                ("page", "1"),
                ("num", "20"),
                ("sort", "opendate"),
                ("asc", "0"),
                ("daima", &code),
            ]),
    )
    .await?;
    parse_stock_trend(&bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::{
        io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
        net::TcpListener,
    };

    const INDUSTRY: &[u8] = include_bytes!("../tests/fixtures/phase4a-eastmoney-industry.json");
    const CONCEPT: &[u8] = include_bytes!("../tests/fixtures/phase4a-eastmoney-concept.json");
    const SINA_NET: &[u8] = include_bytes!("../tests/fixtures/phase4a-sina-netamount.json");
    const SINA_RETAIL: &[u8] = include_bytes!("../tests/fixtures/phase4a-sina-retail-ratio.json");
    const SINA_TREND: &[u8] = include_bytes!("../tests/fixtures/phase4a-sina-trend.json");

    #[test]
    fn sector_fixtures_preserve_yuan_and_rank_and_trend_are_date_scoped() {
        let industry = parse_sectors(INDUSTRY).unwrap();
        let concept = parse_sectors(CONCEPT).unwrap();
        assert_eq!(industry[0].bk_code, "BK1036");
        assert_eq!(industry[0].net_inflow_yuan, 23_824_181_504.0);
        assert_eq!(concept[0].bk_code, "BK0596");
        assert_eq!(concept[0].net_inflow_yuan, 101_049_688_064.0);
        assert!(
            industry
                .windows(2)
                .all(|p| p[0].net_inflow_yuan >= p[1].net_inflow_yuan)
        );
        assert!(industry.last().unwrap().net_inflow_yuan < 0.0);

        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("stock.sqlite3");
        let date = "2026-11-27";
        let day = |date: &str, minute: &str, fetched_at, rows| {
            SectorRank::new(date.into(), minute.into(), fetched_at, rows)
        };
        {
            let mut conn = crate::watchlist::open(&path).unwrap();
            save_sector_rank(
                &mut conn,
                BoardType::Industry,
                &day("2026-11-20", "14:00", 1, parse_sectors(INDUSTRY).unwrap()),
                "2026-11-19",
                false,
            )
            .unwrap();
            save_sector_rank(
                &mut conn,
                BoardType::Industry,
                &day(date, "09:30", 10, industry),
                "2026-11-24",
                false,
            )
            .unwrap();
            save_sector_rank(
                &mut conn,
                BoardType::Industry,
                &day(date, "15:01", 11, parse_sectors(INDUSTRY).unwrap()),
                "2026-11-24",
                false,
            )
            .unwrap();
            let replacement = vec![SectorFlow {
                bk_code: "BK1036".into(),
                bk_name: "半导体".into(),
                net_inflow_yuan: -123.0,
            }];
            save_sector_rank(
                &mut conn,
                BoardType::Industry,
                &day(date, "15:00", 12, replacement),
                "2026-11-24",
                true,
            )
            .unwrap();
            save_sector_rank(
                &mut conn,
                BoardType::Industry,
                &day(date, "15:01", 11, parse_sectors(INDUSTRY).unwrap()),
                "2026-11-24",
                false,
            )
            .unwrap();
            save_sector_rank(
                &mut conn,
                BoardType::Concept,
                &day(date, "09:31", 13, concept),
                "2026-11-24",
                false,
            )
            .unwrap();
        }
        let conn = crate::watchlist::open(&path).unwrap();
        let latest = sector_rank(&conn, BoardType::Industry, date)
            .unwrap()
            .unwrap();
        assert_eq!(latest.rows.len(), 1);
        assert_eq!(latest.fetched_at, 12);
        assert_eq!(latest.snap_minute, "15:01");
        assert_eq!(latest.rows[0].net_inflow_yuan, -123.0);
        assert_eq!(sector_dates(&conn, BoardType::Industry).unwrap(), [date]);
        assert!(
            sector_rank(&conn, BoardType::Industry, "2026-11-26")
                .unwrap()
                .is_none()
        );
        assert_eq!(
            sector_rank(&conn, BoardType::Concept, date)
                .unwrap()
                .unwrap()
                .rows[0]
                .bk_code,
            "BK0596"
        );
        let points = sector_trend(&conn, BoardType::Industry, date, &["BK1036".into()]).unwrap();
        assert_eq!(
            points
                .iter()
                .map(|p| p.snap_minute.as_str())
                .collect::<Vec<_>>(),
            ["09:30", "15:01"]
        );
        assert_eq!(points[0].net_inflow_yuan, 23_824_181_504.0);
        assert_eq!(points[1].net_inflow_yuan, -123.0);
    }

    #[tokio::test]
    async fn constituent_fallback_keeps_primary_page_and_retries_only_the_failed_page() {
        let server = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let address = server.local_addr().unwrap();
        let handler = tokio::spawn(async move {
            for (route, page, status, body) in [
                (
                    "/push2",
                    1,
                    "200 OK",
                    r#"{"rc":0,"data":{"total":3,"diff":[
                    {"f12":"600519","f13":1,"f14":"贵州茅台","f2":1472.36,"f62":"100000000","f184":4.5},
                    {"f12":"002241","f13":0,"f14":"歌尔股份","f2":"-","f3":"-","f62":"-"}]}}"#,
                ),
                ("/push2", 2, "502 Bad Gateway", ""),
                (
                    "/push2delay",
                    2,
                    "200 OK",
                    r#"{"rc":0,"data":{"total":3,"diff":{"0":
                    {"f12":"920871","f13":0,"f14":"北交所样本","f2":"26.35","f62":-22000}}}}"#,
                ),
            ] {
                let (stream, _) = server.accept().await.unwrap();
                let mut socket = BufReader::new(stream);
                let mut line = String::new();
                socket.read_line(&mut line).await.unwrap();
                assert!(line.starts_with(&format!("GET {route}?pn={page}&pz=100")));
                assert!(line.contains("fs=b%3ABK1036"));
                loop {
                    line.clear();
                    if socket.read_line(&mut line).await.unwrap() == 0 || line == "\r\n" {
                        break;
                    }
                }
                socket.get_mut().write_all(format!(
                    "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()
                ).as_bytes()).await.unwrap();
            }
        });
        let primary = format!("http://{address}/push2");
        let delayed = format!("http://{address}/push2delay");
        let client = Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(3))
            .build()
            .unwrap();
        let payload = fetch_constituents(&client, "BK1036", [&primary, &delayed])
            .await
            .unwrap();
        handler.await.unwrap();
        assert_eq!(payload.source, "mixed");
        assert_eq!(
            payload
                .rows
                .iter()
                .map(|r| r.instrument.storage_key())
                .collect::<Vec<_>>(),
            ["SH:stock:600519", "BJ:stock:920871", "SZ:stock:002241"]
        );
        assert_eq!(payload.rows[0].quote.net_inflow_percent, Some(4.5));
        assert_eq!(payload.rows[2].quote.price, None);
        assert_eq!(payload.rows[2].quote.change_percent, None);
        assert_eq!(payload.rows[2].quote.net_inflow_yuan, None);
        let value = serde_json::to_value(&payload).unwrap();
        assert_eq!(value["rows"][0]["netInflowYuan"], 100_000_000.0);
        assert!(value["rows"][2]["price"].is_null());
    }

    #[test]
    fn sina_replay_converts_units_and_resolves_mixed_instruments() {
        let rank = parse_stock_rank(SINA_NET).unwrap();
        assert_eq!(rank.len(), 20);
        assert_eq!(rank[0].instrument.storage_key(), "SZ:stock:300308");
        let first = &rank[0];
        assert_eq!(first.total_net, Some(5_068_842_355.73 / 10_000.));
        assert_eq!(first.turnover_percent, Some(638.072 / 100.));
        assert_eq!(first.change_percent, Some(0.199847 * 100.));
        assert_eq!(first.total_ratio, Some(0.151776 * 100.));
        assert_eq!(first.main_ratio, Some(0.151823 * 100.));
        assert!(
            rank.iter()
                .any(|row| row.instrument.storage_key() == "SH:etf:512100")
        );
        assert!(
            rank.iter()
                .any(|row| row.instrument.storage_key() == "SH:stock:688825")
        );

        let retail = parse_stock_rank(SINA_RETAIL).unwrap();
        assert_eq!(retail[0].instrument.storage_key(), "SH:stock:900942");
        assert_eq!(retail[0].instrument.currency, "USD");
        assert_eq!(retail[0].retail_ratio, Some(0.923415 * 100.));
        assert!(
            retail
                .iter()
                .any(|row| row.instrument.storage_key() == "BJ:stock:920871")
        );
        let trend = parse_stock_trend(SINA_TREND).unwrap();
        assert_eq!(trend.len(), 20);
        assert!(trend.windows(2).all(|p| p[0].date < p[1].date));
        assert_eq!(
            trend.last().unwrap().total_net,
            Some(514_334_185.04 / 10_000.)
        );
    }

    #[tokio::test]
    #[ignore = "read-only check against Eastmoney and Sina"]
    async fn live_phase4a_fund_flows() {
        let client = client().unwrap();
        let (industry, concept, members) = tokio::join!(
            fetch_sectors(&client, BoardType::Industry),
            fetch_sectors(&client, BoardType::Concept),
            constituents(&client, "BK1036"),
        );
        assert!(!industry.unwrap().is_empty());
        assert!(!concept.unwrap().is_empty());
        let members = members.unwrap();
        assert!(!members.rows.is_empty());
        println!(
            "Eastmoney constituents: {} from {}",
            members.rows.len(),
            members.source
        );
        for sort in [
            StockSort::Netamount,
            StockSort::Outamount,
            StockSort::Ratioamount,
            StockSort::R0Net,
            StockSort::R0Out,
            StockSort::R0Ratio,
            StockSort::R3Net,
            StockSort::R3Out,
            StockSort::R3Ratio,
        ] {
            let key = sort.query_key();
            let rank = stock_rank(&client, sort)
                .await
                .unwrap_or_else(|e| panic!("{key}: {e:#}"));
            assert_eq!(rank.rows.len(), 20, "{key}");
            println!("Sina {key}: {} rows", rank.rows.len());
        }
        assert!(
            !stock_trend(&client, "SH:stock:600519")
                .await
                .unwrap()
                .is_empty()
        );
    }
}
