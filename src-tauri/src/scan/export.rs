use std::{collections::HashSet, path::Path, sync::Arc};

use rust_xlsxwriter::{Format, Workbook, XlsxError};
use serde::Deserialize;
use serde_json::Value;
use tauri::{AppHandle, State};
use tauri_plugin_dialog::DialogExt;

use super::{
    ScreenQuery, Workbench,
    screener::{self, StockRow},
};

#[derive(Deserialize)]
pub(crate) struct Sheet {
    name: String,
    headers: Vec<String>,
    rows: Vec<Vec<Value>>,
}

fn write_workbook(path: &Path, sheets: Vec<Sheet>) -> Result<(), XlsxError> {
    let mut book = Workbook::new();
    let header = Format::new().set_bold().set_background_color(0xE8F1FB);
    for data in sheets {
        let sheet = book.add_worksheet().set_name(data.name)?;
        sheet.set_freeze_panes(1, 1)?;
        for (col, title) in data.headers.iter().enumerate() {
            sheet.write_string_with_format(0, col as u16, title, &header)?;
            sheet.set_column_width(
                col as u16,
                (title.chars().count() * 2 + 4).clamp(13, 40) as f64,
            )?;
        }
        for (row, cells) in data.rows.into_iter().enumerate() {
            for (col, value) in cells.into_iter().enumerate() {
                let (r, c) = ((row + 1) as u32, col as u16);
                match value {
                    Value::String(text) => {
                        sheet.write_string(r, c, text)?;
                    }
                    Value::Number(number) => {
                        if let Some(value) = number.as_f64() {
                            sheet.write_number(r, c, value)?;
                        }
                    }
                    Value::Bool(value) => {
                        sheet.write_boolean(r, c, value)?;
                    }
                    _ => {}
                }
            }
        }
    }
    book.save(path)
}

pub(crate) async fn save_path(
    app: &AppHandle,
    filename: &str,
) -> Result<Option<std::path::PathBuf>, String> {
    let (send, recv) = tokio::sync::oneshot::channel();
    app.dialog()
        .file()
        .add_filter("Excel", &["xlsx"])
        .set_file_name(filename)
        .save_file(move |path| {
            let _ = send.send(path);
        });
    let Some(path) = recv.await.map_err(|e| e.to_string())? else {
        return Ok(None);
    };
    let mut path = path.into_path().map_err(|e| e.to_string())?;
    if !path
        .extension()
        .and_then(|s| s.to_str())
        .is_some_and(|s| s.eq_ignore_ascii_case("xlsx"))
    {
        path.set_extension("xlsx");
    }
    Ok(Some(path))
}

async fn save(path: std::path::PathBuf, sheets: Vec<Sheet>) -> Result<Option<String>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        write_workbook(&path, sheets).map_err(|error| format!("无法导出 Excel（{error}）。"))?;
        Ok(Some(path.display().to_string()))
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub(crate) async fn scan_export(
    app: AppHandle,
    filename: String,
    sheets: Vec<Sheet>,
) -> Result<Option<String>, String> {
    if sheets.is_empty()
        || sheets.len() > 2
        || sheets.iter().any(|s| {
            s.headers.is_empty()
                || s.headers.len() > 32
                || s.rows.len() > 280_000
                || s.rows.iter().any(|row| row.len() != s.headers.len())
        })
    {
        return Err("Excel 导出表格大小或列数无效。".into());
    }
    let Some(path) = save_path(&app, &filename).await? else {
        return Ok(None);
    };
    save(path, sheets).await
}

fn screener_sheet(rows: Vec<StockRow>) -> Sheet {
    let headers = [
        "股票代码",
        "名称",
        "最新价",
        "涨跌幅(%)",
        "最高",
        "最低",
        "昨收",
        "成交量",
        "成交额",
        "换手率(%)",
        "量比",
        "行业",
        "概念",
        "交易所",
        "数据日期",
    ];
    let rows = rows
        .into_iter()
        .map(|row| {
            serde_json::json!([
                format!("{}.{}", row.code, row.exchange),
                row.name,
                row.price,
                row.change,
                row.high,
                row.low,
                row.previous_close,
                row.volume,
                row.amount,
                row.turnover,
                row.volume_ratio,
                row.industry,
                row.concepts.join("、"),
                row.market,
                row.trade_date
            ])
            .as_array()
            .unwrap()
            .to_vec()
        })
        .collect();
    Sheet {
        name: "行情条件筛选".into(),
        headers: headers.map(str::to_owned).to_vec(),
        rows,
    }
}

#[tauri::command]
pub(crate) async fn scan_export_screen(
    app: AppHandle,
    state: State<'_, Arc<Workbench>>,
    online: bool,
    mut query: ScreenQuery,
) -> Result<Option<String>, String> {
    let Some(path) = save_path(&app, "行情条件筛选.xlsx").await? else {
        return Ok(None);
    };
    let rows = if online {
        query.page = 1;
        let mut rows = Vec::new();
        let mut keys = HashSet::new();
        loop {
            let page = screener::fetch(&state.client, &query, 1000, true).await?;
            for row in page.rows {
                if !keys.insert((row.exchange.clone(), row.code.clone())) {
                    return Err("东方财富结果分页出现重复股票，请重新导出。".into());
                }
                rows.push(row);
            }
            if !page.has_next {
                break rows;
            }
            query.page += 1;
        }
    } else {
        screener::local(state.database.clone(), query, true)
            .await?
            .rows
    };
    save(path, vec![screener_sheet(rows)]).await
}
