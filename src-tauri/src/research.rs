pub(crate) mod leaderboard;
pub(crate) mod news;
pub(crate) mod unusual;

use anyhow::{Context, Result, bail};
use chrono::{NaiveDate, Utc};
use reqwest::{Client, RequestBuilder, Url};
use rusqlite::{Connection, OptionalExtension, params};
use serde::Serialize;
use serde_json::Value;
use std::time::Duration;

const USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";

pub(crate) fn client() -> Result<Client> {
    Ok(Client::builder()
        .timeout(Duration::from_secs(15))
        .user_agent(USER_AGENT)
        .gzip(true)
        .build()?)
}

pub(super) async fn body(request: RequestBuilder) -> Result<String> {
    let mut response = request.send().await?.error_for_status()?;
    let mut data = Vec::new();
    while let Some(chunk) = response.chunk().await? {
        if data.len() + chunk.len() > 8 * 1024 * 1024 {
            bail!("上游响应超过 8 MiB");
        }
        data.extend_from_slice(&chunk);
    }
    Ok(match String::from_utf8(data) {
        Ok(text) => text,
        Err(error) => encoding_rs::GB18030.decode(error.as_bytes()).0.into_owned(),
    })
}

pub(super) fn json(text: &str) -> Result<Value> {
    let text = text.trim_start_matches('\u{feff}').trim_start();
    let text = if text.starts_with('{') {
        text
    } else {
        text.split_once('(')
            .map(|(_, body)| body)
            .context("上游未返回 JSON 对象")?
    };
    let mut decoder = serde_json::Deserializer::from_str(text);
    Ok(serde::Deserialize::deserialize(&mut decoder)?)
}

pub(super) fn string(value: &Value) -> String {
    match value {
        Value::String(text) => text.trim().to_owned(),
        Value::Number(number) => number.to_string(),
        _ => String::new(),
    }
}

pub(super) fn number(value: &Value) -> Option<f64> {
    value
        .as_f64()
        .or_else(|| value.as_str()?.parse().ok())
        .filter(|value| value.is_finite())
}

pub(super) fn today() -> NaiveDate {
    Utc::now()
        .with_timezone(&chrono_tz::Asia::Shanghai)
        .date_naive()
}

pub(super) fn web_url(value: &str) -> Option<Url> {
    let url = Url::parse(value).ok()?;
    (matches!(url.scheme(), "http" | "https")
        && url.host_str().is_some()
        && url.username().is_empty()
        && url.password().is_none())
    .then_some(url)
}

pub(super) fn host_is(url: &Url, domain: &str) -> bool {
    url.host_str().is_some_and(|host| {
        host == domain
            || host
                .strip_suffix(domain)
                .is_some_and(|prefix| prefix.ends_with('.'))
    })
}

pub(super) fn setting(conn: &Connection, key: &str) -> Result<Option<String>> {
    Ok(conn
        .query_row(
            "SELECT value FROM research_settings WHERE key = ?",
            [key],
            |row| row.get(0),
        )
        .optional()?)
}

pub(super) fn save_setting(conn: &Connection, key: &str, value: &str) -> Result<()> {
    conn.execute("INSERT INTO research_settings VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value = excluded.value", params![key, value])?;
    Ok(())
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Feed<T> {
    pub data: T,
    pub fetched_at: i64,
}

impl<T> Feed<T> {
    pub fn new(data: T) -> Self {
        Self {
            data,
            fetched_at: Utc::now().timestamp(),
        }
    }
}

#[tauri::command]
pub(crate) fn research_open_url(app: tauri::AppHandle, url: String) -> Result<(), String> {
    use tauri_plugin_opener::OpenerExt;
    let url = web_url(&url).ok_or("原文链接无效")?;
    app.opener()
        .open_url(url.to_string(), None::<&str>)
        .map_err(|error| error.to_string())
}

#[tauri::command]
pub(crate) fn research_stock(
    market: String,
    code: String,
) -> Result<crate::instrument::Instrument, String> {
    crate::instrument::Instrument::from_key(&market, "stock", &code)
        .ok_or_else(|| format!("无法识别 A 股标的 {code}.{market}"))
}
