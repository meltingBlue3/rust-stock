use std::time::Duration;

use base64::{Engine, engine::general_purpose::STANDARD};
use chrono::Utc;
use hmac::{Hmac, Mac};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::Sha256;
use tauri::{AppHandle, Emitter};
use tauri_plugin_notification::NotificationExt;

use crate::signal_monitor::SignalEvent;

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(default, rename_all = "camelCase")]
pub(crate) struct Channels {
    pub local: bool,
    pub feishu: String,
    pub feishu_secret: String,
    pub dingtalk: String,
    pub mention_all: bool,
}

impl Default for Channels {
    fn default() -> Self {
        Self {
            local: true,
            feishu: String::new(),
            feishu_secret: String::new(),
            dingtalk: String::new(),
            mention_all: false,
        }
    }
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Channel {
    Local,
    Feishu,
    Dingtalk,
}

pub(crate) fn client() -> reqwest::Result<reqwest::Client> {
    reqwest::Client::builder()
        .timeout(Duration::from_secs(8))
        .redirect(reqwest::redirect::Policy::none())
        .build()
}

fn validated_url(channel: Channel, input: &str) -> Result<reqwest::Url, String> {
    let url = reqwest::Url::parse(input.trim()).map_err(|_| "请输入有效的机器人 Webhook。")?;
    let host = url.host_str().unwrap_or("");
    let valid = match channel {
        Channel::Feishu => {
            matches!(host, "open.feishu.cn" | "open.larksuite.com")
                && url
                    .path()
                    .strip_prefix("/open-apis/bot/v2/hook/")
                    .is_some_and(|token| !token.is_empty())
        }
        Channel::Dingtalk => {
            host == "oapi.dingtalk.com"
                && url.path() == "/robot/send"
                && url
                    .query_pairs()
                    .any(|(key, value)| key == "access_token" && !value.is_empty())
        }
        Channel::Local => false,
    };
    if !valid
        || url.scheme() != "https"
        || url.port().is_some()
        || url.fragment().is_some()
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return Err("Webhook 须使用对应平台的 HTTPS 机器人地址。".into());
    }
    Ok(url)
}

impl Channels {
    pub fn normalize(&mut self) -> Result<(), String> {
        self.feishu = self.feishu.trim().to_string();
        self.feishu_secret = self.feishu_secret.trim().to_string();
        self.dingtalk = self.dingtalk.trim().to_string();
        for (channel, input) in [
            (Channel::Feishu, &self.feishu),
            (Channel::Dingtalk, &self.dingtalk),
        ] {
            if !input.is_empty() {
                validated_url(channel, input)?;
            }
        }
        Ok(())
    }
}

async fn post(
    client: &reqwest::Client,
    url: &reqwest::Url,
    channel: Channel,
    secret: &str,
    message: &str,
    mention: bool,
) -> Result<(i64, String), String> {
    let data = match channel {
        Channel::Feishu => {
            let text = if mention {
                format!("<at user_id=\"all\">所有人</at> {message}")
            } else {
                message.to_string()
            };
            let mut value = json!({"msg_type":"text","content":{"text":text}});
            if !secret.is_empty() {
                let timestamp = Utc::now().timestamp().to_string();
                let key = format!("{timestamp}\n{secret}");
                let signer = Hmac::<Sha256>::new_from_slice(key.as_bytes())
                    .expect("HMAC accepts arbitrary key lengths");
                value["sign"] = json!(STANDARD.encode(signer.finalize().into_bytes()));
                value["timestamp"] = json!(timestamp);
            }
            value
        }
        Channel::Dingtalk => {
            json!({"msgtype":"text","text":{"content":message},"at":{"isAtAll":mention}})
        }
        Channel::Local => unreachable!(),
    };
    let response = client
        .post(url.clone())
        .json(&data)
        .send()
        .await
        .map_err(|error| format!("请求失败（{}）。", error.without_url()))?;
    let status = response.status();
    if !status.is_success() {
        return Err(format!("Webhook 返回 HTTP {status}。"));
    }
    let body: Value = response
        .json()
        .await
        .map_err(|_| "Webhook 未返回有效 JSON。")?;
    let code = body
        .get("code")
        .or_else(|| body.get("StatusCode"))
        .or_else(|| body.get("errcode"))
        .and_then(Value::as_i64)
        .ok_or("Webhook 响应缺少状态码。")?;
    let detail = body
        .get("msg")
        .or_else(|| body.get("StatusMessage"))
        .or_else(|| body.get("errmsg"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    Ok((code, detail))
}

pub(crate) async fn webhook(
    client: &reqwest::Client,
    channel: Channel,
    settings: &Channels,
    message: &str,
) -> Result<(), String> {
    let input = match channel {
        Channel::Feishu => &settings.feishu,
        Channel::Dingtalk => &settings.dingtalk,
        Channel::Local => unreachable!(),
    };
    let url = validated_url(channel, input)?;
    let (mut code, detail) = post(
        client,
        &url,
        channel,
        &settings.feishu_secret,
        message,
        settings.mention_all,
    )
    .await?;
    let detail = detail.to_lowercase();
    if code != 0
        && settings.mention_all
        && ["permission", "权限", "mention", "所有人", "at all"]
            .iter()
            .any(|s| detail.contains(s))
    {
        (code, _) = post(
            client,
            &url,
            channel,
            &settings.feishu_secret,
            message,
            false,
        )
        .await?;
    }
    if code == 0 {
        Ok(())
    } else {
        Err(format!("Webhook 拒绝消息（状态码 {code}）。"))
    }
}

pub(crate) async fn test(
    app: &AppHandle,
    client: &reqwest::Client,
    channel: Channel,
    settings: &Channels,
) -> Result<(), String> {
    match channel {
        Channel::Local => {
            let _ = app.emit("signal-test", ());
            app.notification()
                .builder()
                .title("Rust Stock · 测试通知")
                .body("本地信号通知测试")
                .extra("signalTest", true)
                .show()
                .map_err(|e| e.to_string())
        }
        _ => webhook(client, channel, settings, "Rust Stock · 信号监控通知测试").await,
    }
}

pub(crate) async fn deliver(
    app: &AppHandle,
    client: &reqwest::Client,
    settings: &Channels,
    events: &[SignalEvent],
) -> Vec<String> {
    deliver_batches(events, |batch| deliver_batch(app, client, settings, batch)).await
}

async fn deliver_batches<'a, T, F>(
    events: &'a [T],
    mut send: impl FnMut(&'a [T]) -> F,
) -> Vec<String>
where
    F: std::future::Future<Output = String>,
{
    const MAX_BATCH_EVENTS: usize = 8;
    let mut statuses = Vec::with_capacity(events.len());
    for batch in events.chunks(MAX_BATCH_EVENTS) {
        let status = send(batch).await;
        statuses.extend(std::iter::repeat_n(status, batch.len()));
    }
    statuses
}

async fn deliver_batch(
    app: &AppHandle,
    client: &reqwest::Client,
    settings: &Channels,
    events: &[SignalEvent],
) -> String {
    let Some(latest) = events.last() else {
        return String::new();
    };
    let title = format!("Rust Stock · {} 条技术信号", events.len());
    let message = events
        .iter()
        .rev()
        .map(|event| {
            format!(
                "{} · {} · {} · {:.4}",
                event.name,
                event.period_label,
                event.signal.kind.label(),
                event.signal.price
            )
        })
        .collect::<Vec<_>>()
        .join("\n");
    let local = if settings.local {
        let delivered = app
            .notification()
            .builder()
            .title(&title)
            .body(&message)
            .extra("signalEventId", latest.id)
            .show()
            .is_ok();
        Some(if delivered {
            "本地已推送".to_string()
        } else {
            "系统通知失败".to_string()
        })
    } else {
        None
    };
    let text = format!("{title}\n{message}");
    let send = |channel, enabled: bool, label: &'static str| {
        let text = &text;
        async move {
            if !enabled {
                return None;
            }
            Some(match webhook(client, channel, settings, text).await {
                Ok(()) => format!("{label}已推送"),
                Err(reason) => format!("{label}失败（{reason}）"),
            })
        }
    };
    let (feishu, dingtalk) = tokio::join!(
        send(Channel::Feishu, !settings.feishu.is_empty(), "飞书"),
        send(Channel::Dingtalk, !settings.dingtalk.is_empty(), "钉钉"),
    );
    let status = [local, feishu, dingtalk]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" · ");
    if status.is_empty() {
        "通知渠道未启用".into()
    } else {
        status
    }
}

pub(crate) fn play_audio(events: &[SignalEvent], voice: bool) {
    #[cfg(windows)]
    {
        use std::{
            os::windows::process::CommandExt,
            process::{Command, Stdio},
        };
        let spoken = if voice {
            events
                .iter()
                .take(5)
                .map(|e| format!("{} {}", e.name, e.signal.kind.label()))
                .collect::<Vec<_>>()
                .join("，")
        } else {
            String::new()
        };
        let _ = Command::new("powershell.exe")
            .args(["-NoProfile", "-NonInteractive", "-Command", "[System.Media.SystemSounds]::Asterisk.Play(); if ($env:RUST_STOCK_SIGNAL_SPEECH) { Add-Type -AssemblyName System.Speech; $speaker = New-Object System.Speech.Synthesis.SpeechSynthesizer; $speaker.Speak($env:RUST_STOCK_SIGNAL_SPEECH); $speaker.Dispose() }"])
            .env("RUST_STOCK_SIGNAL_SPEECH", spoken).creation_flags(0x08000000)
            .stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn();
    }
    #[cfg(not(windows))]
    let _ = (events, voice);
}

#[cfg(test)]
mod tests {
    use super::deliver_batches;

    #[tokio::test]
    async fn delivery_includes_every_event_and_keeps_each_batch_outcome() {
        let events: Vec<_> = (1..=17).collect();
        let mut batches = Vec::new();
        let statuses = deliver_batches(&events, |batch| {
            batches.push(batch.to_vec());
            std::future::ready(if batch[0] == 9 { "失败" } else { "已推送" }.into())
        })
        .await;
        assert_eq!(batches.iter().map(Vec::len).collect::<Vec<_>>(), [8, 8, 1]);
        assert_eq!(batches.concat(), events);
        assert_eq!(statuses[..8], ["已推送"; 8]);
        assert_eq!(statuses[8..16], ["失败"; 8]);
        assert_eq!(statuses[16..], ["已推送"]);
    }
}
