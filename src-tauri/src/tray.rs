use std::sync::{Arc, atomic::Ordering};

use serde::Serialize;
use tauri::{
    AppHandle, Emitter, Manager,
    menu::{Menu, MenuItem, PredefinedMenuItem},
    tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent},
};
use tauri_plugin_notification::NotificationExt;

use crate::{alerts::AlertEvent, commands::AppState, signal_monitor};

pub const TRAY_ID: &str = "main-tray";
const MENU_STATUS: &str = "tray-status";
const MENU_SHOW: &str = "tray-show";
const MENU_JUMP_ALERT: &str = "tray-jump-alert";
const MENU_JUMP_SIGNAL: &str = "tray-jump-signal";
const MENU_JUMP_PLANS: &str = "tray-jump-plans";
const MENU_QUIT: &str = "tray-quit";

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FocusAlertEvent {
    pub ts_code: String,
    pub instrument_key: Option<String>,
    pub event_id: Option<i64>,
}

pub fn show_and_focus_main_window(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.unminimize();
        let _ = window.show();
        let _ = window.set_focus();
    }
}

pub fn focus_alert_target(
    app: &AppHandle,
    ts_code: String,
    instrument_key: Option<String>,
    event_id: Option<i64>,
) {
    show_and_focus_main_window(app);
    let _ = app.emit(
        "focus-alert-instrument",
        FocusAlertEvent {
            ts_code,
            instrument_key,
            event_id,
        },
    );
}

pub fn shutdown_and_exit(app: &AppHandle) {
    if let Some(state) = app.try_state::<AppState>() {
        state.allow_exit.store(true, Ordering::SeqCst);
        let _ = state.shutdown_tx.send(true);
    }
    let _ = app.remove_tray_by_id(TRAY_ID);
    app.exit(0);
}

fn tooltip_text(app: &AppHandle, enabled_alert_count: usize) -> String {
    let count = app
        .try_state::<Arc<signal_monitor::Monitor>>()
        .map_or(0, |m| m.tray_state().0);
    if enabled_alert_count > 0 || count > 0 {
        format!("Rust Stock · 信号 {count} 只 · 价位预警 {enabled_alert_count} 条")
    } else {
        "Rust Stock · 多市场看盘（后台运行中）".to_string()
    }
}

fn build_tray_menu(
    app: &AppHandle,
    enabled_alert_count: usize,
    latest_event: Option<&AlertEvent>,
) -> tauri::Result<Menu<tauri::Wry>> {
    let status_label = tooltip_text(app, enabled_alert_count);
    let status_item = MenuItem::with_id(app, MENU_STATUS, status_label, false, None::<&str>)?;
    let show_item = MenuItem::with_id(app, MENU_SHOW, "打开主窗口", true, None::<&str>)?;
    let plans_item = MenuItem::with_id(
        app,
        MENU_JUMP_PLANS,
        "操作计划与盘中提醒",
        true,
        None::<&str>,
    )?;
    let quit_item = MenuItem::with_id(app, MENU_QUIT, "确认退出（停止监控）", true, None::<&str>)?;
    let sep_top = PredefinedMenuItem::separator(app)?;
    let sep_bottom = PredefinedMenuItem::separator(app)?;

    let alert_item = if let Some(event) = latest_event {
        let jump_label = format!(
            "⚡ {} ({}) {} · 定位",
            event.name,
            event.ts_code,
            event.formatted_threshold()
        );
        Some(MenuItem::with_id(
            app,
            MENU_JUMP_ALERT,
            jump_label,
            true,
            None::<&str>,
        )?)
    } else {
        None
    };
    let signal_item = app
        .try_state::<Arc<signal_monitor::Monitor>>()
        .and_then(|m| m.tray_state().1)
        .map(|event| {
            MenuItem::with_id(
                app,
                MENU_JUMP_SIGNAL,
                format!(
                    "最近信号 · {} {} {}",
                    event.name,
                    event.period_label,
                    event.signal.kind.label()
                ),
                true,
                None::<&str>,
            )
        })
        .transpose()?;
    let mut items: Vec<&dyn tauri::menu::IsMenuItem<tauri::Wry>> =
        vec![&status_item, &sep_top, &show_item, &plans_item];
    if let Some(item) = &alert_item {
        items.push(item);
    }
    if let Some(item) = &signal_item {
        items.push(item);
    }
    items.extend([
        &sep_bottom as &dyn tauri::menu::IsMenuItem<tauri::Wry>,
        &quit_item,
    ]);
    Menu::with_items(app, &items)
}

pub fn setup_tray(
    app: &AppHandle,
    enabled_alert_count: usize,
    latest_event: Option<&AlertEvent>,
) -> tauri::Result<()> {
    let action_handle = app.clone();
    let _ = app.notification().on_action(move |performed| {
        if let Some(extra) = performed
            .notification()
            .map(|notification| notification.extra())
            && let Some(id) = extra
                .get("operationPlanId")
                .and_then(|value| value.as_i64())
        {
            let event = extra
                .get("operationEventId")
                .and_then(|value| value.as_i64());
            crate::trading::plans::focus(&action_handle, Some(id), event);
            return;
        }
        if performed
            .notification()
            .and_then(|n| n.extra().get("signalTest"))
            .and_then(|v| v.as_bool())
            == Some(true)
        {
            show_and_focus_main_window(&action_handle);
            return;
        }
        if let Some(id) = performed
            .notification()
            .and_then(|n| n.extra().get("signalEventId"))
            .and_then(|v| v.as_i64())
        {
            signal_monitor::focus(&action_handle, Some(id));
            return;
        }
        let extra_ts_code = performed
            .notification()
            .and_then(|n| n.extra().get("tsCode"))
            .and_then(|v| v.as_str())
            .map(str::to_string);
        let extra_key = performed
            .notification()
            .and_then(|n| n.extra().get("instrumentKey"))
            .and_then(|v| v.as_str())
            .map(str::to_string);
        let extra_event_id = performed
            .notification()
            .and_then(|n| n.extra().get("eventId"))
            .and_then(|v| v.as_i64());

        if let Some(ts_code) = extra_ts_code {
            focus_alert_target(&action_handle, ts_code, extra_key, extra_event_id);
        } else if let Some(state) = action_handle.try_state::<AppState>()
            && let Ok(guard) = state.latest_alert_event.lock()
            && let Some(event) = guard.as_ref()
        {
            focus_alert_target(
                &action_handle,
                event.ts_code.clone(),
                Some(event.storage_key()),
                Some(event.id),
            );
        } else {
            show_and_focus_main_window(&action_handle);
        }
    });

    let menu = build_tray_menu(app, enabled_alert_count, latest_event)?;
    let mut builder = TrayIconBuilder::with_id(TRAY_ID)
        .tooltip(tooltip_text(app, enabled_alert_count))
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            }
            | TrayIconEvent::DoubleClick {
                button: MouseButton::Left,
                ..
            } = event
            {
                show_and_focus_main_window(tray.app_handle());
            }
        })
        .on_menu_event(|app, event| match event.id().as_ref() {
            MENU_SHOW => show_and_focus_main_window(app),
            MENU_JUMP_SIGNAL => signal_monitor::focus(app, None),
            MENU_JUMP_PLANS => crate::trading::plans::focus(app, None, None),
            MENU_JUMP_ALERT => {
                let target = app
                    .try_state::<AppState>()
                    .and_then(|state| state.latest_alert_event.lock().ok().and_then(|g| g.clone()));
                if let Some(alert_event) = target {
                    focus_alert_target(
                        app,
                        alert_event.ts_code.clone(),
                        Some(alert_event.storage_key()),
                        Some(alert_event.id),
                    );
                } else {
                    show_and_focus_main_window(app);
                }
            }
            MENU_QUIT => shutdown_and_exit(app),
            _ => {}
        });

    if let Some(icon) = app.default_window_icon() {
        builder = builder.icon(icon.clone());
    }

    builder.build(app)?;
    Ok(())
}

pub fn refresh_tray(
    app: &AppHandle,
    enabled_alert_count: usize,
    latest_event: Option<&AlertEvent>,
) {
    let Some(tray) = app.tray_by_id(TRAY_ID) else {
        return;
    };
    let _ = tray.set_tooltip(Some(tooltip_text(app, enabled_alert_count)));
    if let Ok(menu) = build_tray_menu(app, enabled_alert_count, latest_event) {
        let _ = tray.set_menu(Some(menu));
    }
}

pub fn send_alert_notification(app: &AppHandle, event: &AlertEvent) {
    let title = if event.alert_id == 0 {
        format!("测试预警通知：{} ({})", event.name, event.ts_code)
    } else {
        format!("价位预警触发：{} ({})", event.name, event.ts_code)
    };
    let change_str = match event.change_percent {
        Some(pct) if pct > 0.0 => format!("（+{pct:.2}%）"),
        Some(pct) => format!("（{pct:.2}%）"),
        None => String::new(),
    };
    let price_str = event.formatted_trigger_price();
    let body = if event.alert_id == 0 {
        format!(
            "现价 {price_str}{change_str} · 行情时间 {}（点击通知或托盘菜单可定位至 {}）。",
            event.quote_time, event.ts_code
        )
    } else {
        format!(
            "现价 {price_str}{change_str} 已触及 {} · 来源：{}（{}）。",
            event.formatted_threshold(),
            event.source,
            event.quote_time
        )
    };

    let _ = app
        .notification()
        .builder()
        .title(title)
        .body(body)
        .extra("tsCode", &event.ts_code)
        .extra("instrumentKey", event.storage_key())
        .extra("eventId", event.id)
        .show();
}
