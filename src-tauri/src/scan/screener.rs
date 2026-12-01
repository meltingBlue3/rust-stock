use std::{collections::HashSet, path::PathBuf};

use anyhow::Result;
use rusqlite::{Connection, params, params_from_iter, types::Value as SqlValue};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::watchlist;

const MARKETS: &str = r#"(MARKET in ("上交所主板","深交所主板","深交所创业板","上交所科创板","上交所风险警示板","深交所风险警示板","北京证券交易所"))"#;
const FIELDS: &str = "SECUCODE,SECURITY_CODE,SECURITY_NAME_ABBR,NEW_PRICE,CHANGE_RATE,VOLUME_RATIO,HIGH_PRICE,LOW_PRICE,PRE_CLOSE_PRICE,VOLUME,DEAL_AMOUNT,TURNOVERRATE,MARKET,CONCEPT,INDUSTRY,MAX_TRADE_DATE";
const PATTERNS: &[&str] = &[
    "MACD_GOLDEN_FORK",
    "KDJ_GOLDEN_FORK",
    "BREAKUP_MA_5DAYS",
    "LONG_AVG_ARRAY",
    "SHORT_AVG_ARRAY",
    "LOW_FUNDS_INFLOW",
    "HIGH_FUNDS_OUTFLOW",
    "BREAK_THROUGH",
    "UPPER_LARGE_VOLUME",
    "DOWN_NARROW_VOLUME",
    "HEAVEN_RULE",
    "UPSIDE_VOLUME",
    "ONE_DAYANG_LINE",
    "TWO_DAYANG_LINES",
    "RISE_SUN",
    "POWER_FULGUN",
    "RESTORE_JUSTICE",
    "FIRST_DAWN",
    "MORNING_STAR",
    "UPPER_4DAYS",
    "UPPER_8DAYS",
    "UPPER_9DAYS",
    "DOWN_7DAYS",
    "BEARISH_ENGULFING",
    "REVERSING_HAMMER",
    "SHOOTING_STAR",
    "EVENING_STAR",
    "PREGNANT",
    "BLACK_CLOUD_TOPS",
    "NARROW_FINISH",
];

#[derive(Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub(crate) struct ScreenQuery {
    pub page: u32,
    keyword: String,
    market: String,
    industry: String,
    concept: String,
    min_price: Option<f64>,
    max_price: Option<f64>,
    min_change: Option<f64>,
    max_change: Option<f64>,
    patterns: Vec<String>,
    popularity: u32,
    concern: u32,
    rising: u32,
    falling: u32,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct StockRow {
    pub code: String,
    pub exchange: String,
    pub name: String,
    pub market: String,
    pub industry: String,
    pub concepts: Vec<String>,
    pub trade_date: Option<String>,
    pub price: Option<f64>,
    pub change: Option<f64>,
    pub volume_ratio: Option<f64>,
    pub high: Option<f64>,
    pub low: Option<f64>,
    pub previous_close: Option<f64>,
    pub volume: Option<f64>,
    pub amount: Option<f64>,
    pub turnover: Option<f64>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Page {
    pub rows: Vec<StockRow>,
    pub total: usize,
    pub has_next: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Snapshot {
    total: usize,
    trade_date: Option<String>,
    synced_at: Option<i64>,
    complete: bool,
    industries: Vec<String>,
    concepts: Vec<String>,
}

fn online_filter(query: &ScreenQuery) -> Result<String, String> {
    let mut filter = MARKETS.to_owned();
    let keyword = query.keyword.trim();
    if !keyword.is_empty() {
        if keyword.chars().count() > 40
            || keyword.contains(['"', '\\', '(', ')'])
            || keyword.chars().any(char::is_control)
        {
            return Err("选股关键词包含不支持的字符。".into());
        }
        let upper = keyword.to_ascii_uppercase();
        let code = |s: &str| s.len() == 6 && s.bytes().all(|b| b.is_ascii_digit());
        let (field, value) = if upper
            .split_once('.')
            .is_some_and(|(c, m)| code(c) && matches!(m, "SH" | "SZ" | "BJ"))
        {
            ("SECUCODE", upper.as_str())
        } else if code(keyword) {
            ("SECURITY_CODE", keyword)
        } else {
            ("SECURITY_NAME_ABBR", keyword)
        };
        filter.push_str(&format!("({field} in (\"{value}\"))"));
    }
    for key in &query.patterns {
        if !PATTERNS.contains(&key.as_str()) {
            return Err("技术形态参数无效。".into());
        }
        filter.push_str(&format!("({key}=\"1\")"));
    }
    for (key, op, value, allowed) in [
        ("UPP_DAYS", ">=", query.popularity, &[3, 5, 7][..]),
        (
            "CONCERN_RANK_7DAYS",
            "<=",
            query.concern,
            &[10, 50, 100][..],
        ),
        ("UPNDAY", ">=", query.rising, &[3, 5, 8][..]),
        ("DOWNNDAY", ">=", query.falling, &[3, 5, 8, 10, 14][..]),
    ] {
        if value > 0 {
            if !allowed.contains(&value) {
                return Err("排名或连涨跌条件无效。".into());
            }
            filter.push_str(&format!("({key}{op}{value})"));
        }
    }
    Ok(filter)
}

fn number(value: &Value) -> Option<f64> {
    value
        .as_f64()
        .or_else(|| value.as_str()?.trim().trim_end_matches('%').parse().ok())
        .filter(|v| v.is_finite())
}

fn stock_row(row: &Value) -> Result<StockRow, String> {
    let (code, exchange) = row["SECUCODE"]
        .as_str()
        .and_then(|s| s.split_once('.'))
        .filter(|(code, exchange)| {
            code.len() == 6
                && code.bytes().all(|b| b.is_ascii_digit())
                && matches!(*exchange, "SH" | "SZ" | "BJ")
        })
        .ok_or_else(|| "东方财富选股返回了无效证券代码。".to_string())?;
    let str_field = |field: &str| row[field].as_str().unwrap_or_default().trim().to_owned();
    let raw = &row["CONCEPT"];
    let decoded = raw
        .as_str()
        .and_then(|s| serde_json::from_str::<Vec<String>>(s).ok());
    let concepts = if let Some(array) = raw.as_array() {
        array
            .iter()
            .filter_map(Value::as_str)
            .map(str::to_owned)
            .collect()
    } else if let Some(decoded) = decoded {
        decoded
    } else {
        raw.as_str()
            .unwrap_or_default()
            .split([';', '；', '、'])
            .map(str::to_owned)
            .collect()
    };
    Ok(StockRow {
        code: code.into(),
        exchange: exchange.into(),
        name: str_field("SECURITY_NAME_ABBR"),
        market: str_field("MARKET"),
        industry: str_field("INDUSTRY"),
        concepts: concepts
            .into_iter()
            .map(|s: String| s.trim().to_owned())
            .filter(|s| !s.is_empty() && s != "-")
            .collect(),
        trade_date: row["MAX_TRADE_DATE"]
            .as_str()
            .and_then(|s| s.get(..10))
            .filter(|s| chrono::NaiveDate::parse_from_str(s, "%Y-%m-%d").is_ok())
            .map(str::to_owned),
        price: number(&row["NEW_PRICE"]),
        change: number(&row["CHANGE_RATE"]),
        volume_ratio: number(&row["VOLUME_RATIO"]),
        high: number(&row["HIGH_PRICE"]),
        low: number(&row["LOW_PRICE"]),
        previous_close: number(&row["PRE_CLOSE_PRICE"]),
        volume: number(&row["VOLUME"]),
        amount: number(&row["DEAL_AMOUNT"]),
        turnover: number(&row["TURNOVERRATE"]),
    })
}

pub(super) async fn fetch(
    client: &reqwest::Client,
    query: &ScreenQuery,
    page_size: u32,
    stable_order: bool,
) -> Result<Page, String> {
    #[derive(Deserialize)]
    struct ResultPage {
        data: Option<Vec<Value>>,
        count: usize,
        nextpage: bool,
        currentpage: u32,
    }
    let filter = online_filter(query)?;
    let page = query.page.clamp(1, 10_000);
    let mut response = client.get("https://data.eastmoney.com/dataapi/xuangu/list")
        .header(reqwest::header::REFERER, "https://data.eastmoney.com/xuangu/")
        .header(reqwest::header::USER_AGENT, "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/119.0.0.0 Safari/537.36")
        .query(&[("st", if stable_order { "SECUCODE" } else { "CHANGE_RATE" }), ("sr", if stable_order { "1" } else { "-1" }), ("ps", &page_size.to_string()), ("p", &page.to_string()), ("sty", FIELDS),
            ("filter", &filter), ("source", "SELECT_SECURITIES"), ("client", "WEB"), ("hyversion", "v2")])
        .send().await.and_then(reqwest::Response::error_for_status).map_err(|e| format!("东方财富选股请求失败（{}）。", e.without_url()))?
        .json::<Value>().await.map_err(|e| format!("东方财富选股响应无效（{e}）。"))?;
    if response["success"].as_bool() != Some(true) {
        return Err(format!(
            "东方财富选股请求失败（{}）。",
            response["message"].as_str().unwrap_or("未知错误")
        ));
    }
    let result: ResultPage = serde_json::from_value(response["result"].take())
        .map_err(|e| format!("东方财富选股数据无法解析（{e}）。"))?;
    let rows = result
        .data
        .unwrap_or_default()
        .iter()
        .map(stock_row)
        .collect::<Result<Vec<_>, _>>()?;
    if (!rows.is_empty() && result.currentpage != page) || (rows.is_empty() && result.nextpage) {
        return Err("东方财富选股返回了不一致的分页数据。".into());
    }
    // With all fields requested, the reported count can include records the last page omits.
    let total = if !stable_order && !result.nextpage && !rows.is_empty() {
        (page as usize - 1) * page_size as usize + rows.len()
    } else {
        result.count
    };
    Ok(Page {
        rows,
        total,
        has_next: result.nextpage,
    })
}

fn local_page(conn: &Connection, q: &ScreenQuery, all: bool) -> Result<Page> {
    let mut sql = String::from(" FROM all_stock_info WHERE 1=1");
    let mut values = Vec::new();
    let keyword = q.keyword.trim();
    if !keyword.is_empty() {
        sql.push_str(" AND (instr(upper(secucode), upper(?))>0 OR instr(name, ?)>0)");
        values.extend([
            SqlValue::Text(keyword.to_owned()),
            SqlValue::Text(keyword.to_owned()),
        ]);
    }
    for (clause, value) in [
        (" AND market=?", q.market.trim()),
        (" AND industry=?", q.industry.trim()),
        (" AND instr(concepts, ?)>0", q.concept.trim()),
    ] {
        if !value.is_empty() {
            sql.push_str(clause);
            values.push(SqlValue::Text(value.to_owned()));
        }
    }
    for (clause, value) in [
        (" AND price>=?", q.min_price),
        (" AND price<=?", q.max_price),
        (" AND change_rate>=?", q.min_change),
        (" AND change_rate<=?", q.max_change),
    ] {
        if let Some(value) = value {
            sql.push_str(clause);
            values.push(SqlValue::Real(value));
        }
    }
    let page_size = 30;
    let offset = (q.page.clamp(1, 10_000) as usize - 1) * page_size;
    let total = conn.query_row(
        &format!("SELECT count(*){sql}"),
        params_from_iter(&values),
        |row| row.get::<_, u32>(0),
    )? as usize;
    let mut select = format!("SELECT payload{sql} ORDER BY trade_date DESC, secucode");
    if !all {
        select.push_str(" LIMIT ? OFFSET ?");
        values.extend([
            SqlValue::Integer(page_size as i64),
            SqlValue::Integer(offset as i64),
        ]);
    }
    let mut stmt = conn.prepare(&select)?;
    let rows = stmt
        .query_map(params_from_iter(&values), |row| row.get::<_, String>(0))?
        .map(|row| Ok(serde_json::from_str(&row?)?))
        .collect::<Result<Vec<StockRow>>>()?;
    Ok(Page {
        rows,
        total,
        has_next: !all && offset + page_size < total,
    })
}

pub(super) async fn local(path: PathBuf, q: ScreenQuery, all: bool) -> Result<Page, String> {
    watchlist::with_database(path, move |conn| local_page(conn, &q, all)).await
}

pub(super) async fn snapshot(path: PathBuf) -> Result<Snapshot, String> {
    watchlist::with_database(path, |conn| {
        let (total, trade_date) = conn.query_row(
            "SELECT count(*), max(trade_date) FROM all_stock_info",
            [],
            |row| Ok((row.get::<_, u32>(0)? as usize, row.get(1)?)),
        )?;
        let (synced_at, complete) = conn
            .query_row(
                "SELECT synced_at, complete FROM stock_snapshot_status WHERE id=1",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .or_else(|e| match e {
                rusqlite::Error::QueryReturnedNoRows => Ok((None, false)),
                _ => Err(e),
            })?;
        let mut stmt = conn.prepare(
            "SELECT DISTINCT industry FROM all_stock_info WHERE industry != '' ORDER BY industry",
        )?;
        let industries = stmt
            .query_map([], |row| row.get(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let mut stmt = conn.prepare(
            "SELECT DISTINCT value FROM all_stock_info, json_each(concepts) ORDER BY value",
        )?;
        let concepts = stmt
            .query_map([], |row| row.get(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(Snapshot {
            total,
            trade_date,
            synced_at,
            complete,
            industries,
            concepts,
        })
    })
    .await
}

pub(super) async fn save_page(
    path: PathBuf,
    rows: Vec<StockRow>,
    synced_at: i64,
) -> Result<(), String> {
    watchlist::with_database(path, move |conn| {
        let tx = conn.transaction()?;
        tx.execute("INSERT INTO stock_snapshot_status VALUES (1, ?, 0) ON CONFLICT(id) DO UPDATE SET synced_at=excluded.synced_at, complete=0", [synced_at])?;
        {
            let mut stmt = tx.prepare("INSERT OR REPLACE INTO all_stock_info VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)")?;
            for row in rows {
                stmt.execute(params![format!("{}.{}", row.code, row.exchange), row.name, row.market, row.industry,
                    serde_json::to_string(&row.concepts)?, row.trade_date, row.price, row.change, serde_json::to_string(&row)?])?;
            }
        }
        tx.commit()?;
        Ok(())
    }).await
}

pub(super) async fn finish_sync(path: PathBuf, keys: HashSet<String>) -> Result<(), String> {
    watchlist::with_database(path, move |conn| {
        let tx = conn.transaction()?;
        let mut select = tx.prepare("SELECT secucode FROM all_stock_info")?;
        let stale = select
            .query_map([], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        drop(select);
        for key in stale.iter().filter(|key| !keys.contains(*key)) {
            tx.execute("DELETE FROM all_stock_info WHERE secucode=?", [key])?;
        }
        tx.execute("UPDATE stock_snapshot_status SET complete=1 WHERE id=1", [])?;
        tx.commit()?;
        Ok(())
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn snapshot_retains_partial_pages_and_reconciles_on_success() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("stock.sqlite3");
        let sh = stock_row(&serde_json::json!({
            "SECUCODE":"600519.SH","SECURITY_NAME_ABBR":"贵州茅台","MARKET":"上交所主板","INDUSTRY":"酿酒行业",
            "CONCEPT":["沪股通","白酒"],"NEW_PRICE":"1500.30","CHANGE_RATE":"-0.12%","MAX_TRADE_DATE":"2026-11-30"
        })).unwrap();
        let bj = stock_row(&serde_json::json!({
            "SECUCODE":"920685.BJ","SECURITY_NAME_ABBR":"新芝生物","MARKET":"北京证券交易所","INDUSTRY":"通用设备",
            "CONCEPT":"合成生物","NEW_PRICE":13.49,"CHANGE_RATE":2.10,"MAX_TRADE_DATE":"2026-11-28 00:00:00"
        })).unwrap();
        save_page(path.clone(), vec![sh.clone(), bj], 1)
            .await
            .unwrap();
        finish_sync(
            path.clone(),
            HashSet::from(["600519.SH".into(), "920685.BJ".into()]),
        )
        .await
        .unwrap();
        assert!(snapshot(path.clone()).await.unwrap().complete);

        save_page(path.clone(), vec![sh], 2).await.unwrap();
        let partial = snapshot(path.clone()).await.unwrap();
        assert!(!partial.complete);
        assert_eq!(
            (
                partial.total,
                partial.industries.len(),
                partial.concepts.len()
            ),
            (2, 2, 3)
        );
        let query = ScreenQuery {
            keyword: "6005".into(),
            concept: "白酒".into(),
            min_price: Some(1500.0),
            max_change: Some(0.0),
            ..ScreenQuery::default()
        };
        let results = local(path.clone(), query, false).await.unwrap();
        assert_eq!(results.total, 1);
        assert_eq!(results.rows[0].price, Some(1500.30));
        finish_sync(path.clone(), HashSet::from(["600519.SH".into()]))
            .await
            .unwrap();
        let completed = snapshot(path).await.unwrap();
        assert!(completed.complete);
        assert_eq!(completed.total, 1);
        assert_eq!(completed.trade_date.as_deref(), Some("2026-11-30"));
    }

    #[test]
    fn encodes_legacy_eastmoney_filters() {
        let query = ScreenQuery {
            keyword: "000001.sz".into(),
            patterns: vec!["MACD_GOLDEN_FORK".into()],
            popularity: 3,
            concern: 50,
            rising: 8,
            falling: 14,
            ..ScreenQuery::default()
        };
        let filter = online_filter(&query).unwrap();
        assert!(filter.ends_with(r#"(SECUCODE in ("000001.SZ"))(MACD_GOLDEN_FORK="1")(UPP_DAYS>=3)(CONCERN_RANK_7DAYS<=50)(UPNDAY>=8)(DOWNNDAY>=14)"#));
    }
}
