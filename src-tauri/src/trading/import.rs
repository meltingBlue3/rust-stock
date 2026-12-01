use std::{fs, path::Path};

use anyhow::{Context, Result, bail, ensure};
use calamine::{Data, Reader, Xlsx, open_workbook};
use chrono::{NaiveDate, NaiveDateTime, NaiveTime};
use rusqlite::{Connection, TransactionBehavior, params};
use rust_xlsxwriter::Workbook;
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, State};
use tauri_plugin_dialog::DialogExt;

use super::{Direction, Trade, insert};
use crate::{
    commands::AppState, instrument::Instrument, scan::export::save_path, watchlist::with_database,
};

const HEADERS: [&str; 11] = [
    "成交日期",
    "成交时间",
    "证券代码",
    "证券名称",
    "市场名称",
    "操作",
    "成交均价",
    "成交数量",
    "手续费",
    "印花税",
    "其他杂费",
];

const DATES: &[&str] = &["成交日期", "发生日期", "交割日期", "委托日期", "交易日期"];
const CODES: &[&str] = &["证券代码", "股票代码"];

#[derive(Default, Serialize, Deserialize)]
pub(crate) struct Receipt {
    total: usize,
    imported: usize,
    skipped: usize,
    failed: usize,
    errors: Vec<String>,
}

fn clean(raw: &str) -> &str {
    raw.trim_matches(|c: char| c.is_whitespace() || matches!(c, '\u{feff}' | '\'' | '"' | '='))
}

fn header_position(rows: &[Vec<String>]) -> Option<usize> {
    rows.iter().take(10).position(|row| {
        row.iter().any(|cell| DATES.contains(&clean(cell)))
            && row.iter().any(|cell| CODES.contains(&clean(cell)))
    })
}

fn spreadsheet_cell(cell: &Data) -> String {
    if let Data::DateTime(value) = cell
        && let Some(date) = value.as_datetime()
    {
        if value.as_f64() < 1.0 {
            return date.time().format("%H:%M:%S").to_string();
        }
        return date.format("%Y-%m-%d %H:%M:%S").to_string();
    }
    cell.to_string()
}

fn file_rows(path: &Path) -> Result<Vec<Vec<String>>> {
    ensure!(
        fs::metadata(path)?.len() <= 32 * 1024 * 1024,
        "导入文件须小于 32 MB。"
    );
    let ext = path
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    if ext == "xlsx" {
        let mut workbook: Xlsx<_> = open_workbook(path)?;
        let mut names = workbook.sheet_names();
        names.sort_by_key(|name| name != "交易记录");
        for name in names {
            let range = workbook.worksheet_range(&name)?;
            let first_row = range.start().map_or(0, |(index, _)| index as usize);
            if first_row >= 10 {
                continue;
            }
            let mut rows = vec![Vec::new(); first_row];
            rows.extend(
                range
                    .rows()
                    .map(|row| row.iter().map(spreadsheet_cell).collect()),
            );
            if header_position(&rows).is_some() {
                return Ok(rows);
            }
        }
        bail!("各工作表的前 10 行均未找到成交日期和证券代码列。");
    }
    ensure!(
        matches!(ext.as_str(), "csv" | "xls"),
        "请选择 .xlsx、.csv 或 Tab 分隔文本 .xls。"
    );
    let bytes = fs::read(path)?;
    let content = if bytes.starts_with(&[0xff, 0xfe]) {
        encoding_rs::UTF_16LE.decode(&bytes).0
    } else if bytes.starts_with(&[0xfe, 0xff]) {
        encoding_rs::UTF_16BE.decode(&bytes).0
    } else if let Ok(utf8) = std::str::from_utf8(&bytes) {
        utf8.into()
    } else {
        let (text, _, invalid) = encoding_rs::GB18030.decode(&bytes);
        ensure!(!invalid, "文件无法按 UTF-8 或 GBK 解码。");
        text
    };
    let delimiter = if ext == "xls"
        || content
            .lines()
            .take(10)
            .any(|line| line.contains('\t') && line.contains("证券代码"))
    {
        b'\t'
    } else {
        b','
    };
    let rows = csv::ReaderBuilder::new()
        .delimiter(delimiter)
        .has_headers(false)
        .flexible(true)
        .from_reader(content.as_bytes())
        .records()
        .map(|row| row.map(|r| r.iter().map(str::to_string).collect()))
        .collect::<std::result::Result<_, _>>()?;
    Ok(rows)
}

fn import_instrument(code: &str, market: &str) -> Result<Instrument> {
    let upper = market.to_ascii_uppercase();
    let exchange = if market.contains('沪')
        || market.contains("上海")
        || matches!(upper.as_str(), "SH" | "SS" | "SSE")
    {
        Some("SH")
    } else if market.contains('深') || matches!(upper.as_str(), "SZ" | "SZSE") {
        Some("SZ")
    } else if market.contains("北京")
        || market.contains("北交")
        || matches!(upper.as_str(), "BJ" | "BSE")
    {
        Some("BJ")
    } else if market.contains('港') || matches!(upper.as_str(), "HK" | "HKEX" | "SEHK") {
        Some("HK")
    } else if market.contains('美') || matches!(upper.as_str(), "US" | "NASDAQ" | "NYSE" | "AMEX")
    {
        Some("US")
    } else {
        None
    };
    ensure!(
        market.is_empty() || exchange.is_some(),
        "无法识别交易市场「{market}」。"
    );
    let code = code
        .strip_suffix(".0")
        .filter(|digits| !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()))
        .unwrap_or(code);
    ensure!(!code.is_empty(), "证券代码为空。");
    let instrument = match exchange {
        Some(market) if code.bytes().all(|b| b.is_ascii_digit()) && market != "US" => {
            let width = if market == "HK" { 5 } else { 6 };
            ensure!(code.len() <= width, "证券代码「{code}」与交易市场不符。");
            Instrument::from_parts(market, &format!("{code:0>width$}"))
        }
        Some("US") => {
            let upper = code.to_ascii_uppercase();
            let symbol = upper.strip_suffix(".US").unwrap_or(&upper);
            Instrument::from_parts("US", symbol).or_else(|| Instrument::lookup(code).ok())
        }
        _ => Instrument::lookup(code).ok(),
    }
    .with_context(|| format!("无法识别证券代码「{code}」。"))?;
    ensure!(
        exchange.is_none_or(|market| instrument.market == market),
        "证券代码「{code}」与交易市场不符。"
    );
    Ok(instrument)
}

fn trade_time(date: &str, time: &str) -> Result<NaiveDateTime> {
    let date_only = date.split([' ', 'T']).next().unwrap_or("");
    let date = ["%Y-%m-%d", "%Y/%m/%d", "%Y%m%d"]
        .iter()
        .find_map(|format| NaiveDate::parse_from_str(date_only, format).ok())
        .with_context(|| format!("无效成交日期「{date}」"))?;
    let time = if time.is_empty() {
        ""
    } else {
        time.split_whitespace().last().unwrap_or(time)
    };
    let time = if time.is_empty() {
        NaiveTime::MIN
    } else {
        let normalized = if time.bytes().all(|b| b.is_ascii_digit()) && time.len() <= 6 {
            format!("{time:0>6}")
        } else {
            time.to_string()
        };
        ["%H:%M:%S", "%H:%M", "%H%M%S", "%H:%M:%S%.f"]
            .iter()
            .find_map(|format| NaiveTime::parse_from_str(&normalized, format).ok())
            .with_context(|| format!("无效成交时间「{time}」"))?
    };
    Ok(date.and_time(time))
}

fn parse_row(header: &[String], row: &[String]) -> Result<Option<Trade>> {
    let cell = |aliases: &[&str]| {
        aliases
            .iter()
            .find_map(|alias| {
                header
                    .iter()
                    .position(|name| clean(name) == *alias)
                    .and_then(|index| row.get(index))
                    .map(|value| clean(value))
                    .filter(|value| !value.is_empty())
            })
            .unwrap_or("")
    };
    let direction = cell(&["操作", "买卖标志", "业务名称", "交易方向", "方向"]);
    let direction = if direction.contains("买入") || direction.eq_ignore_ascii_case("buy") {
        Direction::Buy
    } else if direction.contains("卖出") || direction.eq_ignore_ascii_case("sell") {
        Direction::Sell
    } else {
        return Ok(None);
    };
    let price = cell(&["成交均价", "成交价格", "成交价", "价格"])
        .replace(',', "")
        .parse::<f64>()
        .context("无效成交价格")?;
    let amount = cell(&["成交数量", "发生数量", "成交股数", "数量"])
        .replace(',', "")
        .parse::<f64>()
        .context("无效成交数量")?;
    ensure!(
        amount.fract() == 0.0 && amount.abs() <= 9_007_199_254_740_991.0,
        "成交数量须为整数。"
    );
    let fee = [
        &["手续费", "佣金"][..],
        &["印花税"],
        &["过户费"],
        &["其他杂费", "其他费"],
    ]
    .iter()
    .try_fold(0.0, |total, aliases| -> Result<f64> {
        let value = cell(aliases);
        if matches!(value, "" | "--" | "-") {
            return Ok(total);
        }
        Ok(total
            + value
                .replace(',', "")
                .parse::<f64>()
                .context("无效费用")?
                .abs())
    })?;
    let raw_date = cell(DATES);
    let separate_time = cell(&["成交时间", "委托时间"]);
    let time = if separate_time.is_empty() {
        raw_date
            .split_once([' ', 'T'])
            .map_or("", |(_, time)| if time == "00:00:00" { "" } else { time })
    } else {
        separate_time
    };
    let mut trade = Trade {
        id: None,
        instrument_key: import_instrument(cell(CODES), cell(&["市场名称", "交易市场", "市场"]))?
            .storage_key(),
        direction,
        price,
        quantity: amount.abs() as i64,
        fee,
        trading_time: trade_time(raw_date, time)?,
        stop_loss: 0.0,
        take_profit: 0.0,
        reason: String::new(),
        notes: String::new(),
        execution_id: cell(&["成交编号", "合同编号", "成交序号", "委托编号"]).to_string(),
    };
    trade.validate()?;
    Ok(Some(trade))
}

fn import_rows(conn: &mut Connection, rows: Vec<Vec<String>>) -> Result<Receipt> {
    let header_index =
        header_position(&rows).context("前 10 行未找到同时含成交日期和证券代码的表头。")?;
    let header = &rows[header_index];
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let mut receipt = Receipt::default();
    for (index, row) in rows.iter().enumerate().skip(header_index + 1) {
        if row.iter().all(|v| v.trim().is_empty()) {
            continue;
        }
        receipt.total += 1;
        match parse_row(header, row) {
            Ok(Some(trade)) => {
                let duplicate: bool = tx.query_row(
                    "SELECT EXISTS(SELECT 1 FROM trading_records WHERE instrument_key=? AND direction=? AND trading_time=?
                     AND price=? AND quantity=? AND execution_id=? AND removed_at IS NULL)",
                    params![trade.instrument_key, trade.direction.as_str(), trade.trading_time, trade.price, trade.quantity, trade.execution_id],
                    |row| row.get(0),
                )?;
                if duplicate {
                    receipt.skipped += 1;
                } else {
                    insert(&tx, &trade)?;
                    receipt.imported += 1;
                }
            }
            Ok(None) => receipt.skipped += 1,
            Err(error) => {
                receipt.failed += 1;
                if receipt.errors.len() < 20 {
                    receipt
                        .errors
                        .push(format!("第 {} 行 · {error:#}", index + 1));
                }
            }
        }
    }
    tx.execute(
        "INSERT INTO trading_imports (receipt) VALUES (?)",
        [serde_json::to_string(&receipt)?],
    )?;
    tx.commit()?;
    Ok(receipt)
}

#[tauri::command]
pub(crate) async fn trading_import(
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<Option<Receipt>, String> {
    let (send, receive) = tokio::sync::oneshot::channel();
    app.dialog()
        .file()
        .add_filter("交易流水", &["xlsx", "xls", "csv"])
        .pick_file(move |path| {
            let _ = send.send(path);
        });
    let Some(path) = receive.await.map_err(|e| e.to_string())? else {
        return Ok(None);
    };
    let path = path.into_path().map_err(|e| e.to_string())?;
    with_database(state.database_path.clone(), move |conn| {
        import_rows(conn, file_rows(&path)?)
    })
    .await
    .map(Some)
}

fn write_template(path: &Path) -> Result<()> {
    let mut workbook = Workbook::new();
    let guide = workbook.add_worksheet().set_name("使用说明")?;
    guide.set_column_width(0, 100)?;
    for (row, text) in [
        "Rust Stock · 交易记录导入模板",
        "切换到「交易记录」工作表。导入前请删去示例成交。",
        "证券代码使用文本格式，保留前导零。市场填写上海、深圳、北京、港股或美股。",
        "按北京时间填写。日期格式 YYYY-MM-DD，时间格式 HH:MM:SS。操作填写买入或卖出。",
        "费用可留空。手续费、印花税和其他费用将合计入账。",
        "同一批交易请勿重复导入成交查询和交割单。",
    ]
    .into_iter()
    .enumerate()
    {
        guide.write_string(row as u32, 0, text)?;
    }
    let sheet = workbook.add_worksheet().set_name("交易记录")?;
    sheet.set_freeze_panes(1, 0)?;
    for (col, name) in HEADERS.into_iter().enumerate() {
        sheet.set_column_width(col as u16, 15)?;
        sheet.write_string(0, col as u16, name)?;
    }
    for (idx, (date, time, code, name, market, direction, price, quantity, fee, tax, other)) in [
        (
            "2026-08-12",
            "09:31:05",
            "600519",
            "贵州茅台",
            "上海",
            "买入",
            1685.50,
            200,
            5.74,
            0.0,
            0.01,
        ),
        (
            "2026-08-13",
            "10:22:41",
            "000001",
            "平安银行",
            "深圳",
            "买入",
            12.30,
            300,
            1.09,
            0.0,
            0.0,
        ),
        (
            "2026-08-14",
            "14:05:18",
            "600519",
            "贵州茅台",
            "上海",
            "卖出",
            1720.0,
            100,
            4.3,
            3.44,
            0.01,
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let row = (idx + 1) as u32;
        for (col, text) in [date, time, code, name, market, direction]
            .into_iter()
            .enumerate()
        {
            sheet.write_string(row, col as u16, text)?;
        }
        for (col, value) in [price, f64::from(quantity), fee, tax, other]
            .into_iter()
            .enumerate()
        {
            sheet.write_number(row, (col + 6) as u16, value)?;
        }
    }
    workbook.save(path)?;
    Ok(())
}

#[tauri::command]
pub(crate) async fn trading_template(app: AppHandle) -> Result<Option<String>, String> {
    let Some(path) = save_path(&app, "交易记录导入模板.xlsx").await? else {
        return Ok(None);
    };
    tauri::async_runtime::spawn_blocking(move || {
        write_template(&path).map_err(|error| format!("无法保存导入模板（{error}）。"))?;
        Ok(Some(path.display().to_string()))
    })
    .await
    .map_err(|error| error.to_string())?
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::watchlist;

    #[test]
    fn template_round_trips_and_receipt_survives_reopen() {
        let directory = tempfile::tempdir().unwrap();
        let template = directory.path().join("template.xlsx");
        let database = directory.path().join("test.sqlite3");
        write_template(&template).unwrap();
        let mut conn = watchlist::open(&database).unwrap();
        let first = import_rows(&mut conn, file_rows(&template).unwrap()).unwrap();
        assert_eq!(
            (first.total, first.imported, first.skipped, first.failed),
            (3, 3, 0, 0)
        );
        drop(conn);
        let mut reopened = watchlist::open(&database).unwrap();
        let journal =
            super::super::read(&reopened, NaiveDate::from_ymd_opt(2026, 12, 1).unwrap()).unwrap();
        assert_eq!(journal.receipt.unwrap().imported, 3);
        assert_eq!(journal.records[1].input.instrument_key, "SZ:stock:000001");
        let second = import_rows(&mut reopened, file_rows(&template).unwrap()).unwrap();
        assert_eq!(
            (second.total, second.imported, second.skipped, second.failed),
            (3, 0, 3, 0)
        );
    }

    #[test]
    fn broker_import_preserves_market_identity_and_order_references() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("fills.csv");
        fs::write(
            &file,
            concat!(
                "成交日期,证券代码,交易市场,业务名称,成交价格,成交数量,委托编号\n",
                "2026-11-30,02202,HKEX,证券买入,10,100,A\n",
                "2026-11-30,02202,,证券买入,10,100,B\n",
                "2026-11-30,002202,深圳,证券买入,10,100,C\n",
                "2026-11-30,02202,未知市场,证券买入,10,100,D\n",
                "2026-11-30,02202.HK,深圳,证券买入,10,100,E\n",
            ),
        )
        .unwrap();
        let mut conn = watchlist::open(&dir.path().join("fills.sqlite3")).unwrap();
        let first = import_rows(&mut conn, file_rows(&file).unwrap()).unwrap();
        assert_eq!((first.imported, first.skipped, first.failed), (3, 0, 2));
        let journal = super::super::read(&conn, "2026-12-01".parse().unwrap()).unwrap();
        let identities: Vec<_> = journal
            .records
            .iter()
            .map(|row| {
                (
                    row.input.instrument_key.as_str(),
                    row.input.execution_id.as_str(),
                )
            })
            .collect();
        assert_eq!(
            identities,
            [
                ("HK:stock:02202", "A"),
                ("HK:stock:02202", "B"),
                ("SZ:stock:002202", "C")
            ]
        );
        let second = import_rows(&mut conn, file_rows(&file).unwrap()).unwrap();
        assert_eq!((second.imported, second.skipped, second.failed), (0, 3, 2));
    }

    #[test]
    fn gbk_broker_report_sums_fees_and_distinguishes_execution_ids() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("broker.xls");
        let header = "发生日期\t证券代码\t市场名称\t业务名称\t成交价格\t发生数量\t佣金\t印花税\t过户费\t其他费\t合同编号";
        let data = format!(
            "历史成交\n{header}\n20261130\t1\t深圳Ａ股\t证券买入\t12\t100\t2\t1\t0.1\t0.4\tA\n\
            20261130\t1\t深圳Ａ股\t证券买入\t12\t100\t2\t1\t0.1\t0.4\tB\n\
            20261130\t1\t深圳Ａ股\t红利入账\t\t\t\t\t\t\tC\n\
            20261130\t1\t深圳Ａ股\t证券卖出\t无效\t100\t\t\t\t\tD\n"
        );
        let (encoded, _, invalid) = encoding_rs::GBK.encode(&data);
        assert!(!invalid);
        fs::write(&file, encoded).unwrap();
        let mut conn = watchlist::open(&dir.path().join("test.sqlite3")).unwrap();
        let receipt = import_rows(&mut conn, file_rows(&file).unwrap()).unwrap();
        assert_eq!(
            (
                receipt.total,
                receipt.imported,
                receipt.skipped,
                receipt.failed
            ),
            (4, 2, 1, 1)
        );
        let journal =
            super::super::read(&conn, NaiveDate::from_ymd_opt(2026, 12, 1).unwrap()).unwrap();
        assert_eq!(journal.records[0].input.fee, 3.5);
        assert_eq!(journal.records[1].input.execution_id, "B");
    }
}
