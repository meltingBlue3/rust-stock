use std::{collections::HashSet, time::Duration};

use chrono::{NaiveDate, NaiveDateTime, NaiveTime, Utc};
use reqwest::{Client, header};
use rusqlite::{Connection, Transaction, params};
use serde::{Deserialize, Serialize, Serializer};
use serde_json::Value;

use crate::{
    instrument::{Instrument, on_exchange_fund_market},
    sina_quote,
};

const FUND_HOME: &str = "https://fund.eastmoney.com/";
const USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/136.0.0.0 Safari/537.36";
const EXCHANGE_RANKING_LIMIT: usize = 5_000;

pub(crate) fn client() -> reqwest::Result<Client> {
    Client::builder()
        .no_proxy()
        .connect_timeout(Duration::from_secs(4))
        .timeout(Duration::from_secs(6))
        .retry(reqwest::retry::never())
        .user_agent(USER_AGENT)
        .build()
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Fund {
    pub code: String,
    pub name: String,
    pub fund_type: String,
    pub is_on_exchange: bool,
}

impl Fund {
    pub(crate) fn new(code: &str, name: &str, fund_type: &str) -> Result<Self, String> {
        let code = validated_code(code)?;
        Ok(Self {
            code: code.into(),
            name: name.trim().into(),
            fund_type: fund_type.trim().into(),
            is_on_exchange: on_exchange_fund_market(code).is_some(),
        })
    }
}

pub(crate) fn validated_code(code: &str) -> Result<&str, String> {
    let code = code.trim();
    if code.len() == 6 && code.bytes().all(|b| b.is_ascii_digit()) {
        Ok(code)
    } else {
        Err("请输入 6 位基金代码。".into())
    }
}

pub(crate) fn exchange_instrument(code: &str) -> Option<Instrument> {
    let market = on_exchange_fund_market(code)?;
    Instrument::from_key(market, "etf", code)
}

pub(crate) async fn response_text(
    request: reqwest::RequestBuilder,
    referer: &str,
) -> Result<String, String> {
    request
        .header(header::REFERER, referer)
        .send()
        .await
        .and_then(reqwest::Response::error_for_status)
        .map_err(|error| error.without_url().to_string())?
        .text()
        .await
        .map_err(|error| error.without_url().to_string())
}

pub(crate) fn finite_number(raw: &str) -> Option<f64> {
    raw.trim()
        .trim_end_matches('%')
        .parse::<f64>()
        .ok()
        .filter(|v| v.is_finite())
}

pub(crate) fn json_number(value: &Value) -> Option<f64> {
    value
        .as_f64()
        .filter(|v| v.is_finite())
        .or_else(|| finite_number(value.as_str()?))
}

pub(crate) async fn search(
    client: &Client,
    query: &str,
    limit: usize,
) -> Result<Vec<Fund>, String> {
    let query = query.trim();
    if query.is_empty() {
        return Ok(Vec::new());
    }
    let limit = limit.clamp(1, 30);
    let response = response_text(
        client
            .get("https://fundsuggest.eastmoney.com/FundSearch/api/FundSearchAPI.ashx")
            .query(&[("callback", ""), ("m", "1"), ("key", query)]),
        FUND_HOME,
    )
    .await
    .and_then(|body| parse_search(&body));

    let local = Instrument::search_filtered(query, None, Some(&["etf".into()]), limit);
    let mut funds = match response {
        Ok(funds) => funds,
        Err(error) if local.is_empty() => return Err(format!("东方财富基金搜索失败：{error}")),
        Err(_) => Vec::new(),
    };
    funds.extend(
        local
            .into_iter()
            .filter_map(|item| Fund::new(&item.symbol, &item.name, "").ok()),
    );
    let mut seen = HashSet::new();
    funds.retain(|fund| seen.insert(fund.code.clone()));
    funds.truncate(limit);
    Ok(funds)
}

fn parse_search(body: &str) -> Result<Vec<Fund>, String> {
    let data: Value = serde_json::from_str(body).map_err(|e| e.to_string())?;
    if data["ErrCode"].as_i64() != Some(0) {
        return Err("搜索接口返回错误。".into());
    }
    Ok(data["Datas"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|item| {
            let info = item.get("FundBaseInfo")?.as_object()?;
            let code = info
                .get("FCODE")
                .and_then(Value::as_str)
                .or_else(|| item["CODE"].as_str())?;
            let name = item["NAME"]
                .as_str()
                .or_else(|| info.get("SHORTNAME")?.as_str())?;
            let fund_type = info
                .get("FTYPE")
                .and_then(Value::as_str)
                .unwrap_or_default();
            Fund::new(code, name, fund_type)
                .ok()
                .filter(|fund| !fund.name.is_empty())
        })
        .collect())
}

#[derive(Clone, Copy, Debug, Deserialize)]
pub(crate) enum RankingMarket {
    #[serde(rename = "kf")]
    Open,
    #[serde(rename = "fb")]
    Exchange,
}

#[derive(Clone, Copy, Deserialize)]
pub(crate) enum RankingFundType {
    #[serde(rename = "gp")]
    Equity,
    #[serde(rename = "hh")]
    Mixed,
    #[serde(rename = "zq")]
    Bond,
    #[serde(rename = "zs")]
    Index,
    #[serde(rename = "qdii")]
    Qdii,
    #[serde(rename = "fof")]
    Fof,
    #[serde(rename = "etf")]
    Etf,
    #[serde(rename = "lof")]
    Lof,
}

impl RankingMarket {
    fn filter_code(self, filter: Option<RankingFundType>) -> Result<&'static str, String> {
        use RankingFundType::{Bond, Equity, Etf, Fof, Index, Lof, Mixed, Qdii};
        match (self, filter) {
            (Self::Open, None) => Ok("all"),
            (Self::Open, Some(Equity)) => Ok("gp"),
            (Self::Open, Some(Mixed)) => Ok("hh"),
            (Self::Open, Some(Bond)) => Ok("zq"),
            (Self::Open, Some(Index)) => Ok("zs"),
            (Self::Open, Some(Qdii)) => Ok("qdii"),
            (Self::Open, Some(Fof)) => Ok("fof"),
            (Self::Exchange, None) => Ok("ct"),
            (Self::Exchange, Some(Etf)) => Ok("etf"),
            (Self::Exchange, Some(Lof)) => Ok("lof"),
            _ => Err("基金类型与排行榜市场不匹配。".into()),
        }
    }
}

#[derive(Clone, Copy, Deserialize)]
pub(crate) enum RankingSort {
    #[serde(rename = "jnzf")]
    Ytd,
    #[serde(rename = "1nzf")]
    Year,
    #[serde(rename = "short")]
    Short,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RankingItem {
    #[serde(flatten)]
    fund: Fund,
    nav_date: Option<NaiveDate>,
    unit_nav: Option<f64>,
    daily_growth: Option<f64>,
    weekly_growth: Option<f64>,
    three_month_growth: Option<f64>,
    year_growth: Option<f64>,
    ytd_growth: Option<f64>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RankingPage {
    items: Vec<RankingItem>,
    page_index: usize,
    total_pages: usize,
    total_count: usize,
    source: &'static str,
}

pub(crate) async fn ranking(
    client: &Client,
    market: RankingMarket,
    filter: Option<RankingFundType>,
    sort: RankingSort,
    ascending: bool,
    page: usize,
    size: usize,
) -> Result<RankingPage, String> {
    let fund_type = market.filter_code(filter)?;
    let (market_code, referer) = match market {
        RankingMarket::Open => ("kf", "https://fund.eastmoney.com/data/fundranking.html"),
        RankingMarket::Exchange => ("fb", "https://fund.eastmoney.com/data/fbsfundranking.html"),
    };
    let sort = match (market, sort) {
        (_, RankingSort::Ytd) => "jnzf",
        (_, RankingSort::Year) => "1nzf",
        (RankingMarket::Open, RankingSort::Short) => "rzdf",
        (RankingMarket::Exchange, RankingSort::Short) => "zzf",
    };
    let page = page.clamp(1, 10_000);
    let size = size.clamp(1, 50);
    // The exchange feed may ignore ft. Filter before slicing the requested page.
    let exchange_filter =
        filter.filter(|filter| matches!(filter, RankingFundType::Etf | RankingFundType::Lof));
    let (request_page, request_size) = if exchange_filter.is_some() {
        (1, EXCHANGE_RANKING_LIMIT)
    } else {
        (page, size)
    };
    let mut request = client
        .get("https://fund.eastmoney.com/data/rankhandler.aspx")
        .query(&[
            ("op", "ph"),
            ("dt", market_code),
            ("ft", fund_type),
            ("rs", ""),
            ("gs", "0"),
            ("sc", sort),
            ("st", if ascending { "asc" } else { "desc" }),
            ("sd", ""),
            ("ed", ""),
            ("pi", &request_page.to_string()),
            ("pn", &request_size.to_string()),
            ("v", &Utc::now().timestamp_millis().to_string()),
        ]);
    if matches!(market, RankingMarket::Open) {
        request = request.query(&[("qdii", ""), ("tabSubtype", ",,,,"), ("dx", "1")]);
    }
    response_text(request, referer)
        .await
        .and_then(|body| parse_ranking(&body, market, request_page))
        .and_then(|ranking| match exchange_filter {
            Some(filter) => filter_exchange_ranking(ranking, filter, page, size),
            None => Ok(ranking),
        })
        .map_err(|error| format!("东方财富基金排行失败：{error}"))
}

fn filter_exchange_ranking(
    mut ranking: RankingPage,
    filter: RankingFundType,
    page: usize,
    size: usize,
) -> Result<RankingPage, String> {
    if ranking.page_index != 1
        || ranking.total_pages > 1
        || ranking.items.len() != ranking.total_count
    {
        return Err("场内排行响应不完整，暂时无法按类型筛选。".into());
    }
    ranking.items.retain(|item| {
        let name = item.fund.name.to_ascii_uppercase();
        let code = item.fund.code.as_str();
        let is_lof = name.contains("LOF")
            || code.starts_with("16")
            || code.starts_with("501")
            || code.starts_with("502");
        item.fund.is_on_exchange
            && match filter {
                RankingFundType::Etf => !is_lof && name.contains("ETF") && !name.contains("联接"),
                RankingFundType::Lof => is_lof,
                _ => false,
            }
    });
    ranking.total_count = ranking.items.len();
    ranking.total_pages = ranking.total_count.div_ceil(size);
    ranking.page_index = page.min(ranking.total_pages.max(1));
    ranking.items = ranking
        .items
        .into_iter()
        .skip((ranking.page_index - 1) * size)
        .take(size)
        .collect();
    Ok(ranking)
}

fn parse_ranking(
    body: &str,
    market: RankingMarket,
    requested_page: usize,
) -> Result<RankingPage, String> {
    // The supplier wraps JSON rows in a JS object with unquoted property names.
    let (_, data) = body.split_once("datas:").ok_or("缺少排行数据。")?;
    let mut deserializer = serde_json::Deserializer::from_str(data);
    let records = Vec::<String>::deserialize(&mut deserializer).map_err(|e| e.to_string())?;
    let metadata = data
        .rsplit_once(']')
        .map(|(_, tail)| tail)
        .unwrap_or_default();
    let count = |key| {
        metadata
            .split_once(key)
            .and_then(|(_, value)| value.split([',', '}']).next())
            .and_then(|value| value.trim().parse::<usize>().ok())
    };
    let items = records
        .iter()
        .filter_map(|record| {
            let fields: Vec<_> = record.split(',').collect();
            if fields.len() < 17 {
                return None;
            }
            // The exchange feed omits daily return. Its columns from weekly
            // through inception are one position earlier than in the open feed.
            let (fund_type, daily_growth, offset) = match market {
                RankingMarket::Open => ("", finite_number(fields[6]), 0),
                RankingMarket::Exchange => (fields.get(21).copied().unwrap_or_default(), None, 1),
            };
            let fund = Fund::new(fields[0], fields[1], fund_type).ok()?;
            Some(RankingItem {
                fund,
                nav_date: NaiveDate::parse_from_str(fields[3], "%Y-%m-%d").ok(),
                unit_nav: finite_number(fields[4]),
                daily_growth,
                weekly_growth: finite_number(fields[7 - offset]),
                three_month_growth: finite_number(fields[9 - offset]),
                year_growth: finite_number(fields[11 - offset]),
                ytd_growth: finite_number(fields[14 - offset]),
            })
        })
        .collect();
    Ok(RankingPage {
        items,
        page_index: count("pageIndex:")
            .filter(|page| *page > 0)
            .unwrap_or(requested_page),
        total_pages: count("allPages:").ok_or("缺少排行页数。")?,
        total_count: count("allRecords:").ok_or("缺少排行总数。")?,
        source: "东方财富 · rankhandler.aspx",
    })
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct FundValuation {
    pub value: f64,
    pub change_percent: Option<f64>,
    #[serde(serialize_with = "serialize_valuation_time")]
    as_of: NaiveDateTime,
    pub source: &'static str,
}

fn serialize_valuation_time<S>(time: &NaiveDateTime, serializer: S) -> Result<S::Ok, S::Error>
where
    S: Serializer,
{
    serializer.collect_str(time)
}

#[derive(Debug, Serialize)]
pub(crate) struct FundEstimate {
    #[serde(flatten)]
    valuation: FundValuation,
    stale: bool,
}

fn estimate(
    value: &Value,
    growth: &Value,
    time: &str,
    source: &'static str,
) -> Option<FundValuation> {
    let (date, time) = time.trim().split_once([' ', 'T'])?;
    let date = NaiveDate::parse_from_str(date, "%Y-%m-%d").ok()?;
    let time = NaiveTime::parse_from_str(time, "%H:%M:%S")
        .or_else(|_| NaiveTime::parse_from_str(time, "%H:%M"))
        .ok()?;
    Some(FundValuation {
        value: json_number(value).filter(|v| *v > 0.0)?,
        change_percent: json_number(growth),
        as_of: date.and_time(time),
        source,
    })
}

fn parse_fundgz(body: &str, code: &str) -> Option<FundValuation> {
    let body = body
        .trim()
        .strip_prefix("jsonpgz(")?
        .trim_end_matches(';')
        .strip_suffix(')')?;
    let data: Value = serde_json::from_str(body).ok()?;
    if data["fundcode"].as_str()? != code {
        return None;
    }
    estimate(
        &data["gsz"],
        &data["gszzl"],
        data["gztime"].as_str()?,
        "天天基金 · fundgz",
    )
}

fn parse_mobile_estimate(body: &str, code: &str) -> Option<FundValuation> {
    let data: Value = serde_json::from_str(body).ok()?;
    if data["Success"].as_bool() != Some(true) {
        return None;
    }
    let row = data["Datas"]
        .as_array()?
        .iter()
        .find(|row| row["FCODE"].as_str() == Some(code))?;
    estimate(
        &row["GSZ"],
        &row["GSZZL"],
        row["GZTIME"].as_str()?,
        "天天基金 · fundmobapi",
    )
}

fn parse_sina_estimate(fields: &[String]) -> Option<FundValuation> {
    let time = format!("{} {}", fields.get(7)?, fields.get(1)?);
    estimate(
        &Value::from(fields.get(2)?.as_str()),
        &Value::from(fields.get(6)?.as_str()),
        &time,
        "新浪财经 · fu_",
    )
}

fn usable_estimate(
    candidate: Option<FundValuation>,
    published_through: Option<NaiveDate>,
    newest_stale: &mut Option<FundValuation>,
) -> Option<FundEstimate> {
    let valuation = candidate?;
    if published_through.is_some_and(|date| valuation.as_of.date() <= date) {
        if newest_stale
            .as_ref()
            .is_none_or(|previous| valuation.as_of > previous.as_of)
        {
            *newest_stale = Some(valuation);
        }
        return None;
    }
    Some(FundEstimate {
        valuation,
        stale: false,
    })
}

async fn estimate_chain<F1, F2, F3>(
    published_through: Option<NaiveDate>,
    fundgz: F1,
    sina: impl FnOnce() -> F2,
    mobile: impl FnOnce() -> F3,
) -> Option<FundEstimate>
where
    F1: Future<Output = Option<FundValuation>>,
    F2: Future<Output = Option<FundValuation>>,
    F3: Future<Output = Option<FundValuation>>,
{
    let mut newest_stale = None;
    if let Some(value) = usable_estimate(fundgz.await, published_through, &mut newest_stale) {
        return Some(value);
    }
    if let Some(value) = usable_estimate(sina().await, published_through, &mut newest_stale) {
        return Some(value);
    }
    usable_estimate(mobile().await, published_through, &mut newest_stale).or_else(|| {
        newest_stale.map(|valuation| FundEstimate {
            valuation,
            stale: true,
        })
    })
}

pub(crate) async fn estimated_nav(
    client: &Client,
    code: &str,
    published_through: Option<NaiveDate>,
) -> Result<Option<FundEstimate>, String> {
    let code = validated_code(code)?;
    Ok(estimate_chain(
        published_through,
        async {
            let body = response_text(
                client
                    .get(format!("https://fundgz.1234567.com.cn/js/{code}.js"))
                    .query(&[("rt", Utc::now().timestamp_millis())]),
                FUND_HOME,
            )
            .await
            .ok()?;
            parse_fundgz(&body, code)
        },
        || async {
            let key = format!("fu_{code}");
            let fields = sina_quote::fetch_fund_record(client, &key).await.ok()?;
            parse_sina_estimate(&fields)
        },
        || async {
            let body = response_text(
                client
                    .get("https://fundmobapi.eastmoney.com/FundMNewApi/FundMNFInfo")
                    .query(&[
                        ("pageIndex", "1"),
                        ("pageSize", "1"),
                        ("plat", "Android"),
                        ("appType", "ttjj"),
                        ("product", "EFund"),
                        ("Version", "1"),
                        ("deviceid", "1"),
                        ("Ession", "1"),
                        ("Fcodes", code),
                    ]),
                FUND_HOME,
            )
            .await
            .ok()?;
            parse_mobile_estimate(&body, code)
        },
    )
    .await)
}

pub(crate) async fn exchange_quote(client: &Client, code: &str) -> Result<FundValuation, String> {
    let code = validated_code(code)?;
    let key = exchange_instrument(code)
        .and_then(|item| item.sina_code())
        .ok_or("场外基金无场内成交价。")?;
    let fields = sina_quote::fetch_fund_record(client, &key).await?;
    parse_exchange_quote(&fields)
}

fn parse_exchange_quote(fields: &[String]) -> Result<FundValuation, String> {
    let value = fields
        .get(3)
        .and_then(|raw| finite_number(raw))
        .filter(|v| *v > 0.0)
        .ok_or("缺少新浪场内成交价。")?;
    let (Some(date), Some(time)) = (fields.get(30), fields.get(31)) else {
        return Err("缺少新浪场内行情时间。".into());
    };
    let date = NaiveDate::parse_from_str(date, "%Y-%m-%d").map_err(|_| "新浪场内行情日期无效。")?;
    let time = NaiveTime::parse_from_str(time, "%H:%M:%S").map_err(|_| "新浪场内行情时间无效。")?;
    let change_percent = finite_number(&fields[2])
        .filter(|v| *v > 0.0)
        .map(|last_close| 100.0 * (value / last_close - 1.0));
    Ok(FundValuation {
        value,
        change_percent,
        as_of: date.and_time(time),
        source: "新浪财经 · 场内行情",
    })
}

pub(crate) fn list(connection: &Connection) -> rusqlite::Result<Vec<Fund>> {
    connection
        .prepare(
            "SELECT code, name, fund_type FROM followed_funds
         WHERE removed_at IS NULL ORDER BY sort_order, id",
        )?
        .query_map([], |row| {
            let code: String = row.get(0)?;
            Ok(Fund {
                is_on_exchange: on_exchange_fund_market(&code).is_some(),
                code,
                name: row.get(1)?,
                fund_type: row.get(2)?,
            })
        })?
        .collect()
}

pub(crate) fn follow(transaction: &Transaction<'_>, fund: &Fund) -> rusqlite::Result<()> {
    transaction.execute(
        "INSERT INTO followed_funds (code, name, fund_type, is_on_exchange, sort_order)
         VALUES (?1, ?2, ?3, ?4,
                 (SELECT COALESCE(MAX(sort_order), 0) + 1 FROM followed_funds WHERE removed_at IS NULL))
         ON CONFLICT(code) WHERE removed_at IS NULL DO UPDATE SET
           name = excluded.name,
           fund_type = COALESCE(NULLIF(excluded.fund_type, ''), followed_funds.fund_type),
           is_on_exchange = excluded.is_on_exchange",
        params![fund.code, fund.name, fund.fund_type, fund.is_on_exchange],
    )?;
    Ok(())
}

pub(crate) fn unfollow(transaction: &Transaction<'_>, code: &str) -> rusqlite::Result<()> {
    transaction.execute(
        "UPDATE followed_funds SET removed_at = CURRENT_TIMESTAMP WHERE code = ?1 AND removed_at IS NULL",
        [code],
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::{cell::RefCell, future::ready};

    use super::*;

    #[test]
    fn replays_fund_search_and_both_ranking_feeds() {
        let matches =
            parse_search(include_str!("../tests/fixtures/fund-search-110011.json")).unwrap();
        assert_eq!(matches[0].code, "110011");
        assert_eq!(matches[0].fund_type, "QDII-混合偏股");
        assert!(!matches[0].is_on_exchange);
        assert_eq!(
            exchange_instrument("159915").unwrap().ts_code(),
            "159915.SZ"
        );
        assert_eq!(
            exchange_instrument("510300").unwrap().ts_code(),
            "510300.SH"
        );
        assert!(exchange_instrument("110011").is_none());
        assert!(validated_code("510300.SH").is_err());
        assert_eq!(Fund::new(" 000001 ", "基金", "").unwrap().code, "000001");

        let open = parse_ranking(
            include_str!("../tests/fixtures/fund-rank-open.txt"),
            RankingMarket::Open,
            1,
        )
        .unwrap();
        let exchange = parse_ranking(
            include_str!("../tests/fixtures/fund-rank-exchange.txt"),
            RankingMarket::Exchange,
            1,
        )
        .unwrap();
        assert_eq!(open.items.len(), 5);
        assert_eq!(open.items[0].fund.code, "025686");
        assert_eq!(open.items[0].daily_growth, Some(18.16));
        assert_eq!(open.items[0].ytd_growth, Some(52.29));
        assert_eq!(exchange.items[0].fund.code, "561980");
        assert_eq!(exchange.items[0].fund.fund_type, "指数型-股票");
        assert!(exchange.items[0].fund.is_on_exchange);
        assert_eq!(exchange.items[0].unit_nav, Some(0.5503));
        assert_eq!(exchange.items[0].daily_growth, None);
        assert_eq!(exchange.items[0].weekly_growth, Some(6.26));
        assert_eq!(exchange.items[0].three_month_growth, Some(-22.36));
        assert_eq!(exchange.items[0].year_growth, Some(49.31));
        assert_eq!(exchange.items[0].ytd_growth, Some(35.26));
        assert_eq!(exchange.total_pages, 344);
    }

    #[test]
    fn replays_gb18030_estimate_and_exchange_quote_with_distinct_fields() {
        let estimate_bytes = include_bytes!("../tests/fixtures/sina-fund-estimate-110011.gb18030");
        let trade_bytes = include_bytes!("../tests/fixtures/sina-fund-quote-510300.gb18030");
        assert!(sina_quote::parse_fund_record(estimate_bytes, "sh510300").is_none());
        let estimate = parse_sina_estimate(
            &sina_quote::parse_fund_record(estimate_bytes, "fu_110011").unwrap(),
        )
        .unwrap();
        let trade =
            parse_exchange_quote(&sina_quote::parse_fund_record(trade_bytes, "sh510300").unwrap())
                .unwrap();
        assert_eq!(
            (estimate.value, estimate.as_of.to_string()),
            (4.0034, "2026-11-26 16:04:00".into())
        );
        assert_eq!(
            (trade.value, trade.as_of.to_string()),
            (4.162, "2026-11-27 15:34:59".into())
        );
        assert_ne!(estimate.source, trade.source);
    }

    #[tokio::test]
    async fn estimate_fallback_stops_at_first_valid_timed_estimate() {
        let fundgz = r#"jsonpgz({"fundcode":"110011","gsz":"3.0123","gszzl":"0","gztime":"2026-11-27 14:35","dwjz":"2.99"});"#;
        let mobile = r#"{"Success":true,"Datas":[{"FCODE":"999999","GSZ":"8.25","GZTIME":"2026-11-25 14:35"},{"FCODE":"110011","NAV":"2.99","GSZ":"3.0456","GZTIME":"2026-11-27 14:35"}]}"#;
        let invalid = r#"{"Success":true,"Datas":[{"FCODE":"110011","NAV":"2.99","PDATE":"2026-11-27","GSZ":"0"}]}"#;
        let valid_first = estimate_chain(
            NaiveDate::from_ymd_opt(2026, 11, 26),
            ready(parse_fundgz(fundgz, "110011")),
            panic_future,
            panic_future,
        )
        .await
        .unwrap();
        assert!(!valid_first.stale);
        assert_eq!(valid_first.valuation.value, 3.0123);
        assert_eq!(valid_first.valuation.change_percent, Some(0.0));
        assert!(parse_fundgz(fundgz, "110012").is_none());
        assert!(parse_mobile_estimate(invalid, "110011").is_none());

        let calls = RefCell::new(Vec::new());
        let third = estimate_chain(
            NaiveDate::from_ymd_opt(2026, 11, 26),
            async {
                calls.borrow_mut().push("fundgz");
                None
            },
            || {
                calls.borrow_mut().push("sina");
                ready(None)
            },
            || {
                calls.borrow_mut().push("mobile");
                ready(parse_mobile_estimate(mobile, "110011"))
            },
        )
        .await
        .unwrap();
        assert_eq!(calls.into_inner(), ["fundgz", "sina", "mobile"]);
        assert!(!third.stale);
        assert_eq!(third.valuation.value, 3.0456);
        assert_eq!(third.valuation.source, "天天基金 · fundmobapi");
    }

    #[tokio::test]
    async fn published_dates_skip_stale_estimates_and_keep_the_newest_expired_value() {
        let past = r#"jsonpgz({"fundcode":"110011","gsz":"3.01","gztime":"2026-11-26 14:35"});"#;
        let mobile = r#"{"Success":true,"Datas":[{"FCODE":"110011","GSZ":"3.04","GZTIME":"2026-11-27 14:35"}]}"#;
        let sina = || {
            let frame = include_bytes!("../tests/fixtures/sina-fund-estimate-110011.gb18030");
            ready(parse_sina_estimate(
                &sina_quote::parse_fund_record(frame, "fu_110011").unwrap(),
            ))
        };
        for (published_day, stale) in [(26, false), (27, true)] {
            let result = estimate_chain(
                NaiveDate::from_ymd_opt(2026, 11, published_day),
                ready(parse_fundgz(past, "110011")),
                sina,
                || ready(parse_mobile_estimate(mobile, "110011")),
            )
            .await
            .unwrap();
            let json = serde_json::to_value(result).unwrap();
            assert_eq!(json["stale"], stale);
            assert_eq!(json["asOf"], "2026-11-27 14:35:00");
            assert_eq!(json["value"], 3.04);
        }
    }

    #[test]
    fn ranking_filters_match_the_legacy_market_query_values() {
        for code in ["gp", "hh", "zq", "zs", "qdii", "fof", "etf", "lof"] {
            let filter = serde_json::from_value(Value::String(code.into())).unwrap();
            let (market, other) = if matches!(code, "etf" | "lof") {
                (RankingMarket::Exchange, RankingMarket::Open)
            } else {
                (RankingMarket::Open, RankingMarket::Exchange)
            };
            assert_eq!(market.filter_code(Some(filter)).unwrap(), code);
            assert!(other.filter_code(Some(filter)).is_err());
        }
        assert_eq!(RankingMarket::Open.filter_code(None).unwrap(), "all");
        assert_eq!(RankingMarket::Exchange.filter_code(None).unwrap(), "ct");
    }

    #[test]
    fn exchange_ranking_filters_the_complete_feed_before_paginating() {
        let mixed = r#"var rankData = {datas:[
            "510300,沪深300ETF,HS300,2026-11-27,4.13,4.13,1,2,3,4,5,6,7,8,9,2020-01-01,",
            "160119,南方中证500ETF联接(LOF)A,NF500,2026-11-27,1.58,1.68,1,2,3,4,5,6,7,8,9,2020-01-01,",
            "163208,诺安油气能源,NAYQ,2026-11-27,1.22,1.22,1,2,3,4,5,6,7,8,9,2020-01-01,",
            "551500,科创债ETF易方达,KCZ,2026-11-27,1.02,1.02,1,2,3,4,5,6,7,8,9,2025-07-17,"
        ],allRecords:4,pageIndex:1,pageNum:5000,allPages:1};"#;
        let ranked = || parse_ranking(mixed, RankingMarket::Exchange, 1).unwrap();
        let etf = filter_exchange_ranking(ranked(), RankingFundType::Etf, 2, 1).unwrap();
        assert_eq!((etf.total_count, etf.total_pages), (2, 2));
        assert_eq!(etf.items[0].fund.code, "551500");
        let bond_etf = exchange_instrument(&etf.items[0].fund.code).unwrap();
        assert_eq!(bond_etf.storage_key(), "SH:etf:551500");
        assert_eq!(bond_etf.sina_code().as_deref(), Some("sh551500"));
        let lof = filter_exchange_ranking(ranked(), RankingFundType::Lof, 1, 2).unwrap();
        assert_eq!(lof.total_count, 2);
        assert_eq!(lof.items[0].fund.code, "160119");
        assert_eq!(lof.items[1].fund.code, "163208");
        let mut partial = ranked();
        partial.total_count += 1;
        assert!(filter_exchange_ranking(partial, RankingFundType::Lof, 1, 2).is_err());
    }

    fn panic_future() -> std::future::Ready<Option<FundValuation>> {
        panic!("estimate fallback called after a successful estimate")
    }

    #[test]
    fn funds_survive_reopen_and_soft_delete_without_touching_the_watchlist() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("phase3.sqlite3");
        let etf = Fund::new("510300", "ETF", "指数型").unwrap();
        let over_the_counter = Fund::new("110011", "混合基金", "混合型").unwrap();
        let mut legacy_bond_etf = Fund::new("551500", "科创债ETF", "债券型").unwrap();
        legacy_bond_etf.is_on_exchange = false;
        {
            let mut conn = crate::watchlist::open(&path).unwrap();
            let tx = conn.transaction().unwrap();
            follow(&tx, &over_the_counter).unwrap();
            follow(&tx, &etf).unwrap();
            follow(&tx, &Fund::new("510300", "沪深300ETF", "").unwrap()).unwrap();
            follow(&tx, &legacy_bond_etf).unwrap();
            tx.commit().unwrap();
        }
        let mut conn = crate::watchlist::open(&path).unwrap();
        let followed = list(&conn).unwrap();
        assert_eq!(
            followed
                .iter()
                .map(|row| row.code.as_str())
                .collect::<Vec<_>>(),
            ["110011", "510300", "551500"]
        );
        assert_eq!(followed[1].name, "沪深300ETF");
        assert_eq!(followed[1].fund_type, "指数型");
        assert!(followed[2].is_on_exchange);
        let tx = conn.transaction().unwrap();
        unfollow(&tx, "110011").unwrap();
        follow(&tx, &over_the_counter).unwrap();
        tx.commit().unwrap();
        assert_eq!(list(&conn).unwrap()[0].code, "510300");
        assert_eq!(
            conn.query_row(
                "SELECT COUNT(*) FROM followed_funds WHERE removed_at IS NOT NULL",
                [],
                |row| row.get::<_, i64>(0)
            )
            .unwrap(),
            1
        );
        assert!(crate::watchlist::list(&conn).unwrap().is_empty());
    }

    #[tokio::test]
    #[ignore = "makes read-only requests to the fund search, ranking, NAV and quote providers"]
    async fn live_fund_search_ranking_and_quotes() {
        use crate::fund_kline;
        let client = client().unwrap();
        let (positions, otc, etf, trade, open_rank, exchange_rank) = tokio::join!(
            search(&client, "510300", 10),
            fund_kline::history(&client, "110011", None, 15),
            fund_kline::history(&client, "510300", None, 15),
            exchange_quote(&client, "510300"),
            ranking(
                &client,
                RankingMarket::Open,
                None,
                RankingSort::Short,
                false,
                1,
                5
            ),
            ranking(
                &client,
                RankingMarket::Exchange,
                None,
                RankingSort::Year,
                false,
                2,
                5
            ),
        );
        assert!(
            positions
                .unwrap()
                .iter()
                .any(|fund| fund.code == "510300" && fund.is_on_exchange)
        );
        assert!(
            search(&client, "110011", 10)
                .await
                .unwrap()
                .iter()
                .any(|fund| fund.code == "110011" && !fund.is_on_exchange)
        );
        let otc = otc.unwrap();
        let etf = etf.unwrap();
        for (code, history) in [("110011", otc), ("510300", etf)] {
            let official = &history.rows[0];
            let estimated = estimated_nav(&client, code, Some(official.date))
                .await
                .unwrap();
            if let Some(estimate) = &estimated {
                assert_eq!(
                    estimate.stale,
                    estimate.valuation.as_of.date() <= official.date
                );
            }
            println!(
                "{code} official: {}",
                serde_json::to_value(official).unwrap()
            );
            println!(
                "{code} estimated: {}",
                serde_json::to_value(estimated).unwrap()
            );
        }
        assert!(trade.as_ref().is_ok_and(|quote| quote.value > 0.0));
        println!(
            "510300 trade: {}",
            serde_json::to_value(trade.unwrap()).unwrap()
        );
        let (open_rank, exchange_rank) = (open_rank.unwrap(), exchange_rank.unwrap());
        assert_eq!(open_rank.items.len(), 5);
        assert_eq!(exchange_rank.page_index, 2);
        assert!(
            open_rank
                .items
                .windows(2)
                .all(|rows| rows[0].daily_growth >= rows[1].daily_growth)
        );
        assert!(
            exchange_rank
                .items
                .windows(2)
                .all(|rows| rows[0].year_growth >= rows[1].year_growth)
        );
        for rank in [open_rank, exchange_rank] {
            println!(
                "rank {} page {}: {} rows of {}, top {}",
                rank.source,
                rank.page_index,
                rank.items.len(),
                rank.total_count,
                rank.items[0].fund.code
            );
        }
        for (market, filter) in [
            (RankingMarket::Open, RankingFundType::Bond),
            (RankingMarket::Exchange, RankingFundType::Etf),
            (RankingMarket::Exchange, RankingFundType::Lof),
        ] {
            let filtered = ranking(&client, market, Some(filter), RankingSort::Ytd, false, 1, 5)
                .await
                .unwrap();
            assert_eq!(filtered.items.len(), filtered.total_count.min(5));
            match filter {
                RankingFundType::Bond => assert!(!filtered.items.is_empty()),
                RankingFundType::Etf => {
                    assert!(!filtered.items.is_empty());
                    assert!(
                        filtered
                            .items
                            .iter()
                            .all(|item| item.fund.name.contains("ETF"))
                    );
                }
                RankingFundType::Lof => assert!(filtered.items.iter().all(|item| {
                    item.fund.is_on_exchange
                        && (!item.fund.name.contains("ETF") || item.fund.name.contains("LOF"))
                })),
                _ => unreachable!(),
            }
            println!(
                "rank {:?} {}: {} rows total",
                market,
                market.filter_code(Some(filter)).unwrap(),
                filtered.total_count
            );
        }
    }
}
