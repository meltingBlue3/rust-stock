mod commands;
mod instrument;
pub mod tdx_mac;
mod tencent;
mod watchlist;

use tauri::Manager;

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .setup(|app| {
            app.manage(commands::AppState {
                database_path: app.path().app_local_data_dir()?.join("stock.sqlite3"),
                quote_client: tencent::client()?,
                mac_config: tdx_mac::MacClientConfig::default(),
            });
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::open_workspace,
            commands::quote_stock,
            commands::daily_kline,
            commands::follow_stock,
            commands::unfollow_stock,
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
