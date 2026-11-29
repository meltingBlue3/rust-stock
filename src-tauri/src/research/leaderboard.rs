use std::{
    collections::{HashMap, HashSet},
    sync::LazyLock,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, bail};
use chrono::{Datelike, Days, NaiveDate, Weekday};
use futures_util::{StreamExt, stream};
use reqwest::Client;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tauri::State;
use tokio::sync::Mutex;

use super::{body, json, number, save_setting, setting, string, today, web_url};
use crate::{
    alerts::beijing_now, commands::AppState, instrument::Instrument, watchlist::with_database,
};

const ENDPOINT: &str = "https://datacenter-web.eastmoney.com/api/data/v1/get";
const REFERER: &str = "https://data.eastmoney.com/stock/tradedetail.html";
const BUILTIN: &str = include_str!("../../data/hot_money_seats.json");

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RankRow {
    instrument: Instrument,
    reason: String,
    price: Option<f64>,
    change: Option<f64>,
    net: Option<f64>,
    buy: Option<f64>,
    sell: Option<f64>,
    turnover: Option<f64>,
    amount: Option<f64>,
    capitalization: Option<f64>,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Dated<T> {
    date: String,
    fallback: bool,
    data: T,
    fetched_at: i64,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Board {
    Rank,
    Ladder,
}

#[derive(Serialize)]
#[serde(untagged)]
pub(crate) enum BoardData {
    Rank(Vec<RankRow>),
    Ladder(Ladder),
}

impl BoardData {
    fn empty(&self) -> bool {
        match self {
            Self::Rank(rows) => rows.is_empty(),
            Self::Ladder(ladder) => ladder.rows.is_empty() && ladder.broken.is_empty(),
        }
    }
}

fn parse_rank(rows: &[Value], date: &str) -> Vec<RankRow> {
    rows.iter()
        .filter_map(|row| {
            let trade_date = string(&row["TRADE_DATE"]);
            if trade_date.split_whitespace().next() != Some(date) {
                return None;
            }
            let mut instrument = Instrument::lookup(&string(&row["SECUCODE"])).ok()?;
            let name = string(&row["SECURITY_NAME_ABBR"]);
            if !name.is_empty() {
                instrument.name = name.into();
            }
            let reason = string(&row["EXPLANATION"]);
            Some(RankRow {
                instrument,
                reason: if reason.is_empty() {
                    string(&row["EXPLAIN"])
                } else {
                    reason
                },
                price: number(&row["CLOSE_PRICE"]),
                change: number(&row["CHANGE_RATE"]),
                net: number(&row["BILLBOARD_NET_AMT"]),
                buy: number(&row["BILLBOARD_BUY_AMT"]),
                sell: number(&row["BILLBOARD_SELL_AMT"]),
                turnover: number(&row["TURNOVERRATE"]),
                amount: number(&row["BILLBOARD_DEAL_AMT"]),
                capitalization: number(&row["FREE_MARKET_CAP"]),
            })
        })
        .collect()
}

async fn report(
    client: &Client,
    name: &str,
    filter: &str,
    sort: &str,
    size: usize,
) -> Result<Vec<Value>> {
    let data = json(
        &body(client.get(ENDPOINT).header("Referer", REFERER).query(&[
            ("reportName", name),
            ("columns", "ALL"),
            ("filter", filter),
            ("sortColumns", sort),
            ("sortTypes", "-1"),
            ("pageNumber", "1"),
            ("pageSize", &size.to_string()),
            ("source", "WEB"),
            ("client", "WEB"),
        ]))
        .await?,
    )?;
    if data["code"].as_i64() == Some(9201) {
        return Ok(vec![]);
    }
    if data["success"].as_bool() != Some(true) {
        bail!(
            "东方财富返回错误 {} {}",
            string(&data["code"]),
            string(&data["message"])
        );
    }
    Ok(data["result"]["data"]
        .as_array()
        .context("东方财富缺少榜单数据")?
        .clone())
}

async fn rank(client: &Client, date: &str) -> Result<Vec<RankRow>> {
    let filter = format!("(TRADE_DATE<='{date}')(TRADE_DATE>='{date}')");
    let rows = report(
        client,
        "RPT_DAILYBILLBOARD_DETAILSNEW",
        &filter,
        "TURNOVERRATE",
        500,
    )
    .await?;
    Ok(parse_rank(&rows, date))
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct LadderStock {
    instrument: Instrument,
    board_type: String,
    time: String,
    description: String,
    height: u32,
    seal: Option<f64>,
    seal_ratio: Option<f64>,
    amount: Option<f64>,
    concepts: Vec<String>,
    heat: Option<f64>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Plate {
    name: String,
    code: String,
    heat: Option<f64>,
    rows: Vec<LadderStock>,
    broken: Vec<LadderStock>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Ladder {
    rows: Vec<LadderStock>,
    broken: Vec<LadderStock>,
    plates: Vec<Plate>,
    hot: Vec<LadderStock>,
    limit_count: usize,
    max_height: u32,
}

fn parse_ladder(response: &Value) -> Result<Ladder> {
    if response["code"].as_u64() != Some(20000) {
        bail!(
            "自在复盘返回错误 {} {}",
            string(&response["code"]),
            string(&response["message"])
        );
    }
    let data = &response["data"];
    let stock = |row: &Value| {
        let code = string(&row["stock_code"]);
        let mut instrument = Instrument::lookup(&code).ok()?;
        let name = string(&row["stock_name"]);
        if !name.is_empty() {
            instrument.name = name.into();
        }
        let mode = string(&row["up_limit_type"]);
        let board_type = match mode.as_str() {
            "一" => "一字",
            "T" => "T字",
            "自" => "自然",
            "炸" => "炸板",
            other if other.starts_with('烂') => "烂板",
            _ => &mode,
        };
        let seal = number(&row["fd_close"]);
        let amount = number(&row["amount"]);
        let seal_ratio = seal
            .zip(amount)
            .filter(|(_, amount)| *amount > 0.0)
            .map(|(seal, amount)| seal / amount * 100.0);
        let concepts = data["stock_info"][&code]["plates"]
            .as_array()
            .into_iter()
            .flatten()
            .map(string)
            .filter(|name| !name.is_empty())
            .collect();
        Some(LadderStock {
            instrument,
            board_type: board_type.to_owned(),
            time: string(&row["up_limit_time"]),
            description: string(&row["up_limit_desc"]),
            height: row["up_limit_keep_times"].as_u64().unwrap_or(0) as u32,
            seal,
            seal_ratio,
            amount,
            concepts,
            heat: number(&data["stocks_hot"][&code]),
        })
    };
    let plate_rows = |key: &str, plate: &str| {
        data[key][plate]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(stock)
            .collect::<Vec<_>>()
    };
    let plates = data["plate"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|row| {
            let code = string(&row[1]);
            if code.is_empty() {
                return None;
            }
            Some(Plate {
                name: string(&row[0]),
                rows: plate_rows("plate_stocks", &code),
                broken: plate_rows("plate_stocks_zb", &code),
                code,
                heat: number(&row[2]),
            })
        })
        .collect::<Vec<_>>();
    let candidates = |key: &str| {
        let mut entries = HashMap::new();
        for rows in data[key]
            .as_object()
            .into_iter()
            .flat_map(|object| object.values())
        {
            for row in rows.as_array().into_iter().flatten().filter_map(stock) {
                entries
                    .entry(row.instrument.symbol.to_string())
                    .or_insert(row);
            }
        }
        entries
    };
    let mut all = candidates("plate_stocks");
    let mut seen = HashSet::new();
    let codes = data["stocks"]
        .as_str()
        .unwrap_or_default()
        .split(',')
        .map(str::trim)
        .filter(|code| !code.is_empty() && seen.insert(*code))
        .collect::<Vec<_>>();
    let mut rows = codes
        .iter()
        .filter_map(|code| all.remove(*code))
        .collect::<Vec<_>>();
    rows.sort_by(|a, b| b.height.cmp(&a.height).then(a.time.cmp(&b.time)));
    let mut broken = candidates("plate_stocks_zb")
        .into_values()
        .collect::<Vec<_>>();
    broken.sort_by(|a, b| {
        a.time
            .cmp(&b.time)
            .then(a.instrument.symbol.cmp(&b.instrument.symbol))
    });
    let mut hot = data["stocks_hot"]
        .as_object()
        .into_iter()
        .flat_map(|object| object.iter())
        .filter_map(|(code, heat)| {
            rows.iter()
                .find(|row| row.instrument.symbol == code.as_str())
                .or_else(|| all.get(code))
                .cloned()
                .or_else(|| {
                    stock(&serde_json::json!({"stock_code":code})).map(|mut row| {
                        row.heat = number(heat);
                        row
                    })
                })
        })
        .collect::<Vec<_>>();
    hot.sort_by(|a, b| {
        b.heat
            .unwrap_or(0.0)
            .total_cmp(&a.heat.unwrap_or(0.0))
            .then(a.instrument.symbol.cmp(&b.instrument.symbol))
    });
    Ok(Ladder {
        rows,
        broken,
        plates,
        hot,
        limit_count: codes.len(),
        max_height: data["max_count"].as_u64().unwrap_or(0) as u32,
    })
}

async fn fetch_board(client: &Client, board: Board, date: &str) -> Result<BoardData> {
    match board {
        Board::Rank => Ok(BoardData::Rank(rank(client, date).await?)),
        Board::Ladder => {
            let response = body(
                client
                    .get("https://api.zizizaizai.com/v3/open/review/uplimit/hot")
                    .query(&[("date1", date), ("limit", "20")]),
            )
            .await?;
            Ok(BoardData::Ladder(parse_ladder(&json(&response)?)?))
        }
    }
}

fn requested_date(date: &str) -> Result<NaiveDate> {
    let parsed = NaiveDate::parse_from_str(date, "%Y-%m-%d").context("交易日应为 YYYY-MM-DD")?;
    if parsed.to_string() != date {
        bail!("交易日应为 YYYY-MM-DD");
    }
    Ok(parsed)
}

async fn dated_board(
    client: &Client,
    board: Board,
    date: Option<String>,
) -> Result<Dated<BoardData>> {
    let today = today();
    let requested = date
        .as_deref()
        .map(requested_date)
        .transpose()?
        .unwrap_or(today);
    let published = !matches!(board, Board::Rank) || chrono::Timelike::hour(&beijing_now()) >= 17;
    let candidates: Vec<_> = if date.is_some() {
        vec![requested]
    } else {
        (0..=12)
            .map(|days| requested - Days::new(days))
            .filter(|day| {
                !matches!(day.weekday(), Weekday::Sat | Weekday::Sun)
                    && (*day != today || published)
            })
            .take(7)
            .collect()
    };
    let candidates = stream::iter(
        candidates
            .into_iter()
            .map(|day| async move { (day, fetch_board(client, board, &day.to_string()).await) }),
    )
    .buffered(3);
    tokio::pin!(candidates);
    let mut first = None;
    while let Some((day, result)) = candidates.next().await {
        match result {
            Ok(data) => {
                let empty = data.empty();
                let response = Dated {
                    date: day.to_string(),
                    fallback: day != requested && !empty,
                    data,
                    fetched_at: chrono::Utc::now().timestamp(),
                };
                if !empty || date.is_some() {
                    return Ok(response);
                }
                if first.is_none() {
                    first = Some(response);
                }
            }
            Err(cause) => return Err(cause).with_context(|| format!("无法读取 {day} 的榜单")),
        }
    }
    if let Some(mut empty) = first {
        empty.date = requested.to_string();
        return Ok(empty);
    }
    bail!("未能找到已发布的交易日")
}

#[tauri::command]
pub(crate) async fn research_board(
    board: Board,
    date: Option<String>,
    client: State<'_, Client>,
) -> Result<Dated<BoardData>, String> {
    dated_board(&client, board, date)
        .await
        .map_err(|error| format!("{error:#}"))
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct Seat {
    branch: String,
    narrative: String,
    buy: f64,
    sell: f64,
    net: f64,
    buy_ratio: Option<f64>,
    sell_ratio: Option<f64>,
}

#[derive(Clone, Serialize)]
pub(crate) struct Seats {
    buy: Vec<Seat>,
    sell: Vec<Seat>,
}

fn parse_seats(rows: Vec<Value>, buy: bool) -> Vec<Seat> {
    let mut seats: Vec<Seat> = Vec::new();
    let mut positions: HashMap<String, usize> = HashMap::new();
    for row in rows {
        let branch = string(&row["OPERATEDEPT_NAME"]);
        if branch.is_empty() {
            continue;
        }
        let buy = number(&row["BUY"]).unwrap_or(0.0);
        let sell = number(&row["SELL"]).unwrap_or(0.0);
        let seat = Seat {
            branch: branch.clone(),
            narrative: string(&row["EXPLANATION"]),
            buy,
            sell,
            net: number(&row["NET"]).unwrap_or(buy - sell),
            buy_ratio: number(&row["TOTAL_BUYRIO"]),
            sell_ratio: number(&row["TOTAL_SELLRIO"]),
        };
        if let Some(position) = positions.get(&branch) {
            if buy + sell > seats[*position].buy + seats[*position].sell {
                seats[*position] = seat;
            }
        } else {
            positions.insert(branch, seats.len());
            seats.push(seat);
        }
    }
    let amount = |seat: &Seat| if buy { seat.buy } else { seat.sell };
    seats.sort_by(|a, b| amount(b).total_cmp(&amount(a)));
    seats
}

#[derive(Default)]
pub(crate) struct SeatCache {
    entries: Mutex<HashMap<(String, String), (Instant, Seats)>>,
}

impl SeatCache {
    async fn get(&self, client: &Client, date: &str, code: &str) -> Result<Seats> {
        let key = (date.to_owned(), code.to_owned());
        let ttl = Duration::from_secs(600);
        {
            let mut entries = self.entries.lock().await;
            entries.retain(|_, (time, _)| time.elapsed() < ttl);
            if let Some((_, seats)) = entries.get(&key) {
                return Ok(seats.clone());
            }
        }
        let filter = format!("(SECURITY_CODE=\"{code}\")(TRADE_DATE='{date}')");
        let (buy, sell) = tokio::try_join!(
            report(client, "RPT_BILLBOARD_DAILYDETAILSBUY", &filter, "BUY", 50),
            report(
                client,
                "RPT_BILLBOARD_DAILYDETAILSSELL",
                &filter,
                "SELL",
                50
            ),
        )?;
        let seats = Seats {
            buy: parse_seats(buy, true),
            sell: parse_seats(sell, false),
        };
        self.entries
            .lock()
            .await
            .insert(key, (Instant::now(), seats.clone()));
        Ok(seats)
    }
}

#[tauri::command]
pub(crate) async fn research_seats(
    date: String,
    code: String,
    client: State<'_, Client>,
    cache: State<'_, SeatCache>,
) -> Result<Seats, String> {
    requested_date(&date).map_err(|error| error.to_string())?;
    if code.len() != 6 || !code.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err("需要六位 A 股代码".to_owned());
    }
    cache
        .get(&client, &date, &code)
        .await
        .map_err(|error| format!("{error:#}"))
}

#[derive(Serialize)]
pub(crate) struct MotionRow {
    instrument: Instrument,
    change: Option<f64>,
    seats: Seats,
}

#[derive(Serialize)]
pub(crate) struct Motions {
    rows: Vec<MotionRow>,
    errors: Vec<String>,
}

#[tauri::command]
pub(crate) async fn research_motions(
    date: String,
    client: State<'_, Client>,
    cache: State<'_, SeatCache>,
) -> Result<Motions, String> {
    let result = async {
        requested_date(&date)?;
        let mut seen = HashSet::new();
        let ranks = rank(&client, &date).await?;
        let mut tasks = stream::iter(
            ranks
                .into_iter()
                .filter(|row| seen.insert(row.instrument.symbol.to_string()))
                .map(|row| {
                    let (date, client, cache) = (&date, client.inner(), cache.inner());
                    async move {
                        let seats = cache.get(client, date, &row.instrument.symbol).await;
                        (row, seats)
                    }
                }),
        )
        .buffer_unordered(6);
        let mut rows = Vec::new();
        let mut errors = Vec::new();
        while let Some((row, seats)) = tasks.next().await {
            match seats {
                Ok(seats) => rows.push(MotionRow {
                    instrument: row.instrument,
                    change: row.change,
                    seats,
                }),
                Err(_) => errors.push(row.instrument.ts_code()),
            }
        }
        Ok(Motions { rows, errors })
    }
    .await;
    result.map_err(|error: anyhow::Error| format!("{error:#}"))
}

static DIRECTORY: LazyLock<Value> =
    LazyLock::new(|| serde_json::from_str(BUILTIN).expect("embedded seat directory"));

fn validate_directory(value: &Value) -> Result<()> {
    let list = value["hot_money_list"]
        .as_array()
        .context("名录缺少游资列表")?;
    let special = &value["special_seats"];
    if special["retail_cluster"]["seats"].as_array().is_none()
        || special["quant_seats"]["seats"].as_array().is_none()
        || list.iter().any(|item| {
            string(&item["name"]).is_empty()
                || item["seats"]
                    .as_array()
                    .is_none_or(|seats| seats.iter().any(|seat| string(&seat["branch"]).is_empty()))
        })
    {
        bail!("名录中的席位或分组格式无效");
    }
    Ok(())
}

#[tauri::command]
pub(crate) async fn research_seat_directory(
    action: String,
    value: Option<Value>,
    url: Option<String>,
    client: State<'_, Client>,
    state: State<'_, AppState>,
) -> Result<Value, String> {
    let path = state.database_path.clone();
    if action == "pull" {
        let url = url
            .and_then(|url| web_url(&url))
            .filter(|url| url.scheme() == "https")
            .ok_or("请输入 HTTPS 名录链接")?;
        let result = async {
            let mut value = json(&body(client.get(url.clone())).await?)?;
            validate_directory(&value)?;
            value["remoteUrl"] = Value::String(url.to_string());
            Ok(value)
        }
        .await;
        return result.map_err(|error: anyhow::Error| format!("{error:#}"));
    }
    with_database(path, move |conn| match action.as_str() {
        "read" => Ok(setting(conn, "seat_directory")?
            .map(|text| serde_json::from_str(&text))
            .transpose()?
            .unwrap_or_else(|| DIRECTORY.clone())),
        "default" => Ok(DIRECTORY.clone()),
        "save" => {
            let value = value.context("缺少游资名录")?;
            validate_directory(&value)?;
            save_setting(conn, "seat_directory", &serde_json::to_string(&value)?)?;
            Ok(value)
        }
        _ => bail!("未知名录操作"),
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replays_fixed_trade_date_rank_seats_and_ladder() {
        let rank: Vec<Value> = serde_json::from_str(include_str!(
            "../../tests/fixtures/phase4b-eastmoney-rank.json"
        ))
        .unwrap();
        let rows = parse_rank(&rank, "2026-11-27");
        assert_eq!(rows.len(), 4);
        assert_eq!(rows[0].instrument.ts_code(), "002148.SZ");
        assert_eq!(rows[0].net, Some(21_859_823.72));
        assert!(parse_rank(&rank, "2026-11-29").is_empty());
        let seats: Vec<Value> = serde_json::from_str(include_str!(
            "../../tests/fixtures/phase4b-eastmoney-seats.json"
        ))
        .unwrap();
        let buys = parse_seats(seats.clone(), true);
        assert!(buys.len() < seats.len());
        assert_eq!(buys[0].buy, 36_914_990.37);
        assert!(buys.windows(2).all(|pair| pair[0].buy >= pair[1].buy));
        let ladder = parse_ladder(
            &json(include_str!(
                "../../tests/fixtures/phase4b-zizizaizai-ladder.json"
            ))
            .unwrap(),
        )
        .unwrap();
        assert_eq!(ladder.limit_count, 5);
        assert_eq!(ladder.broken.len(), 3);
        assert_eq!(ladder.rows[0].instrument.ts_code(), "603030.SH");
        assert_eq!(ladder.rows[0].height, 7);
        assert_eq!(ladder.plates[0].name, "芯片");
    }

    #[tokio::test]
    #[ignore = "read-only live providers"]
    async fn live_phase4b_boards() {
        let client = super::super::client().unwrap();
        let date = "2026-11-27";
        let (rank, ladder, empty, seats) = tokio::join!(
            dated_board(&client, Board::Rank, Some(date.into())),
            dated_board(&client, Board::Ladder, Some(date.into())),
            dated_board(&client, Board::Rank, Some("2026-11-29".into())),
            async { SeatCache::default().get(&client, date, "002148").await },
        );
        let rank = rank.unwrap();
        let ladder = ladder.unwrap();
        let empty = empty.unwrap();
        let seats = seats.unwrap();
        assert_eq!(rank.date, date);
        assert_eq!(ladder.date, date);
        assert!(!rank.data.empty() && !ladder.data.empty());
        assert!(empty.data.empty() && !empty.fallback && empty.date == "2026-11-29");
        assert!(!seats.buy.is_empty() && !seats.sell.is_empty());
    }
}
