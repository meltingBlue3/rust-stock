use std::path::PathBuf;

use rusqlite::Connection;
use serde::Serialize;
use tauri::State;

use crate::{
    instrument::{Instrument, SAMPLE},
    tencent::{self, Quote},
    watchlist::{self, WatchItem},
};

pub(crate) struct AppState {
    pub database_path: PathBuf,
    pub quote_client: reqwest::Client,
}

#[derive(Serialize)]
pub(crate) struct Workspace {
    instrument: Instrument,
    watchlist: Vec<WatchItem>,
}

#[derive(Serialize)]
pub(crate) struct FollowResult {
    quote: Quote,
    watchlist: Vec<WatchItem>,
}

async fn with_database<T: Send + 'static>(
    path: PathBuf,
    operation: impl FnOnce(&mut Connection) -> anyhow::Result<T> + Send + 'static,
) -> Result<T, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let mut connection = watchlist::open(&path)?;
        operation(&mut connection)
    })
    .await
    .map_err(|error| format!("本地数据库任务失败（{error}）。"))?
    .map_err(|error| format!("无法读写本地数据库（{error:#}）。"))
}

#[tauri::command]
pub(crate) async fn open_workspace(state: State<'_, AppState>) -> Result<Workspace, String> {
    let watchlist = with_database(state.database_path.clone(), |connection| {
        watchlist::list(connection)
    })
    .await?;
    Ok(Workspace {
        instrument: SAMPLE,
        watchlist,
    })
}

#[tauri::command]
pub(crate) async fn quote_stock(
    input: String,
    state: State<'_, AppState>,
) -> Result<Quote, String> {
    tencent::fetch(&state.quote_client, Instrument::lookup(&input)?).await
}

#[tauri::command]
pub(crate) async fn follow_stock(
    input: String,
    state: State<'_, AppState>,
) -> Result<FollowResult, String> {
    let instrument = Instrument::lookup(&input)?;
    let quote = tencent::fetch(&state.quote_client, instrument).await?;
    let name = quote.name.clone();
    let watchlist = with_database(state.database_path.clone(), move |connection| {
        watchlist::update(connection, |tx| watchlist::add(tx, instrument, &name))
    })
    .await?;
    Ok(FollowResult { quote, watchlist })
}

#[tauri::command]
pub(crate) async fn unfollow_stock(
    input: String,
    state: State<'_, AppState>,
) -> Result<Vec<WatchItem>, String> {
    let instrument = Instrument::lookup(&input)?;
    with_database(state.database_path.clone(), move |connection| {
        watchlist::update(connection, |tx| watchlist::remove(tx, instrument))
    })
    .await
}
