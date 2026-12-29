//! External notifications (`api/notification.py`, spec `03-tiku-config-misc.md` §7).
//!
//! Uses a dedicated `reqwest::Client` (10s timeout, NO Chaoxing cookies) so
//! credentials/cookies from the Chaoxing session never leak to third-party
//! webhook endpoints.

use std::collections::BTreeMap;
use std::time::Duration;

use configparser::ini::Ini;
use reqwest::header::CONTENT_TYPE;
use serde_json::{json, Value};

use crate::models::value_truthy;

const CONFIG_PATH: &str = "config.ini";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ProviderKind {
    /// `DefaultNotification`: Python `_send` is `pass` (sends nothing).
    Default,
    ServerChan,
    Qmsg,
    Bark,
    Telegram,
}

/// External notification sender equivalent to `Notification` (`DefaultNotification`
/// factory) in `api/notification.py`.
///
/// Provider selection follows `NotificationFactory.create_service` +
/// `DefaultNotification.get_notification_from_config` + `init_notification`:
/// - Non-empty `conf` is used directly; empty `conf` falls back to reading
///   `[notification]` from `config.ini` in the current working directory.
/// - `provider` must be exactly one of `ServerChan`, `Qmsg`, `Bark`, `Telegram`
///   (case-sensitive), or `DefaultNotification` (no-op). Missing/empty provider
///   or an unknown provider disables notifications.
/// - `ServerChan`/`Qmsg`/`Bark` require non-empty `url`; `Telegram` additionally
///   requires non-empty `tg_chat_id`.
#[derive(Debug, Clone)]
pub struct Notifier {
    client: reqwest::Client,
    provider: ProviderKind,
    url: String,
    tg_chat_id: String,
    disabled: bool,
}

impl Notifier {
    pub fn new(conf: &BTreeMap<String, String>) -> Self {
        // Python treats `{}` as falsy: `if not self._conf: self._conf = self._load_config_from_file()`.
        let effective: BTreeMap<String, String> = if conf.is_empty() {
            match load_notification_section(CONFIG_PATH) {
                Some(section) => section,
                None => {
                    log::info!("未找到notification配置，已忽略外部通知功能");
                    return Self::disabled_notifier();
                }
            }
        } else {
            conf.clone()
        };
        Self::from_effective_conf(effective)
    }

    fn disabled_notifier() -> Self {
        Self {
            client: build_client(),
            provider: ProviderKind::Default,
            url: String::new(),
            tg_chat_id: String::new(),
            disabled: true,
        }
    }

    fn from_effective_conf(conf: BTreeMap<String, String>) -> Self {
        let url = conf.get("url").cloned().unwrap_or_default();
        let tg_chat_id = conf.get("tg_chat_id").cloned().unwrap_or_default();

        let (provider, disabled) = match conf.get("provider").map(String::as_str) {
            None | Some("") => {
                log::info!("未找到外部通知配置，已忽略外部通知功能");
                (ProviderKind::Default, true)
            }
            Some("ServerChan") => {
                if url.is_empty() {
                    log::info!("未找到Server酱url配置，已忽略该通知服务");
                    (ProviderKind::ServerChan, true)
                } else {
                    log::info!("已初始化Server酱通知服务，URL: {url}");
                    (ProviderKind::ServerChan, false)
                }
            }
            Some("Qmsg") => {
                if url.is_empty() {
                    log::info!("未找到Qmsg酱url配置，已忽略该通知服务");
                    (ProviderKind::Qmsg, true)
                } else {
                    log::info!("已初始化Qmsg酱通知服务，URL: {url}");
                    (ProviderKind::Qmsg, false)
                }
            }
            Some("Bark") => {
                if url.is_empty() {
                    log::info!("未找到Bark的url配置，已忽略该通知服务");
                    (ProviderKind::Bark, true)
                } else {
                    log::info!("已初始化Bark通知服务，URL: {url}");
                    (ProviderKind::Bark, false)
                }
            }
            Some("Telegram") => {
                if url.is_empty() || tg_chat_id.is_empty() {
                    log::info!("未找到Telegram的url或tg_chat_id配置，已忽略该通知服务");
                    (ProviderKind::Telegram, true)
                } else {
                    log::info!("已初始化Telegram通知服务，Chat_id: {tg_chat_id} URL: {url}");
                    (ProviderKind::Telegram, false)
                }
            }
            // Module global resolves (`DefaultNotification` / alias `Notification`):
            // instantiates DefaultNotification whose `_send` is a no-op.
            Some("DefaultNotification") | Some("Notification") => {
                (ProviderKind::Default, false)
            }
            Some(name) => {
                log::error!("未找到名为 {name} 的通知服务提供商");
                (ProviderKind::Default, true)
            }
        };

        Self {
            client: build_client(),
            provider,
            url,
            tg_chat_id,
            disabled,
        }
    }

    /// Whether external notifications are disabled (Python `self.disabled`).
    pub fn is_disabled(&self) -> bool {
        self.disabled
    }

    /// Construct the exact `reqwest::Request` for a message (pure, no network).
    ///
    /// Per spec §7.2 and `api/notification.py`:
    /// - `ServerChan`: POST `url`, JSON `{"text": msg, "desp": msg}`,
    ///   `Content-Type: application/json;charset=utf-8`.
    /// - `Qmsg`: POST `url` with query `msg=msg`, empty body,
    ///   `Content-Type: application/json;charset=utf-8`.
    /// - `Bark`: POST `url` with query `body=msg`, no explicit headers.
    /// - `Telegram`: POST `url` with form body
    ///   `{"chat_id": tg_chat_id, "text": msg, "parse_mode": "HTML"}`.
    fn build_request(&self, message: &str) -> anyhow::Result<Option<reqwest::Request>> {
        if self.disabled || self.provider == ProviderKind::Default {
            return Ok(None);
        }
        let req = match self.provider {
            ProviderKind::ServerChan => {
                let payload = json!({"text": message, "desp": message});
                self.client
                    .post(&self.url)
                    .header(CONTENT_TYPE, "application/json;charset=utf-8")
                    .body(serde_json::to_vec(&payload)?)
                    .build()?
            }
            ProviderKind::Qmsg => self
                .client
                .post(&self.url)
                .query(&[("msg", message)])
                .header(CONTENT_TYPE, "application/json;charset=utf-8")
                .build()?,
            ProviderKind::Bark => self
                .client
                .post(&self.url)
                .query(&[("body", message)])
                .build()?,
            ProviderKind::Telegram => {
                let form = [
                    ("chat_id", self.tg_chat_id.as_str()),
                    ("text", message),
                    ("parse_mode", "HTML"),
                ];
                self.client.post(&self.url).form(&form).build()?
            }
            ProviderKind::Default => return Ok(None),
        };
        Ok(Some(req))
    }

    /// Send a notification; returns `true` only when the HTTP status is 2xx and
    /// the response body is valid JSON (and, for Telegram, `result.ok` is truthy).
    ///
    /// Disabled or `DefaultNotification` providers send nothing and return `false`.
    ///
    /// `api/notification.py` takes a single `message` string; this two-argument
    /// API formats the message as `content` when `title` is empty, `title` when
    /// `content` is empty, and `"title\ncontent"` when both are non-empty. Pass
    /// `("", message)` to send Python's exact message verbatim.
    pub async fn send(&self, title: &str, content: &str) -> bool {
        if self.disabled {
            return false;
        }
        let message = match (title.is_empty(), content.is_empty()) {
            (true, true) => String::new(),
            (true, false) => content.to_string(),
            (false, true) => title.to_string(),
            (false, false) => format!("{title}\n{content}"),
        };

        let label = match self.provider {
            ProviderKind::ServerChan => "Server酱",
            ProviderKind::Qmsg => "Qmsg酱",
            ProviderKind::Bark => "Bark",
            ProviderKind::Telegram => "Telegram",
            ProviderKind::Default => {
                // Python DefaultNotification._send is `pass` (no request, no error).
                return false;
            }
        };

        let request = match self.build_request(&message) {
            Ok(Some(r)) => r,
            Ok(None) => return false,
            Err(e) => {
                log::error!("{label}请求构建失败: {e}");
                return false;
            }
        };

        let resp = match self.client.execute(request).await {
            Ok(r) => r,
            Err(e) => {
                log::error!("{label}通知发送失败: {e}");
                return false;
            }
        };

        if !resp.status().is_success() {
            log::error!("{label}通知发送失败: HTTP {}", resp.status().as_u16());
            return false;
        }

        let text = match resp.text().await {
            Ok(t) => t,
            Err(e) => {
                log::error!("{label}通知读取响应失败: {e}");
                return false;
            }
        };

        let result: Value = match serde_json::from_str(&text) {
            Ok(v) => v,
            Err(e) => {
                log::error!("{label}返回数据解析失败: {e}");
                return false;
            }
        };

        if self.provider == ProviderKind::Telegram {
            let ok = result.get("ok").map(value_truthy).unwrap_or(false);
            if ok {
                log::info!("{label}通知发送成功: {result}");
                true
            } else {
                log::error!("{label}通知发送失败: {result}");
                false
            }
        } else {
            log::info!("{label}通知发送成功: {result}");
            true
        }
    }
}

fn build_client() -> reqwest::Client {
    reqwest::Client::builder()
        .timeout(Duration::from_secs(10))
        .build()
        .expect("failed to build notification reqwest client")
}

/// Reads `[notification]` from an INI file with configparser semantics
/// (section name case-sensitive, keys lowercased by configparser).
fn load_notification_section(path: &str) -> Option<BTreeMap<String, String>> {
    let mut ini = Ini::new();
    ini.load(path).ok()?;
    let section = ini.get_map_ref().get("notification")?;
    let mut out = BTreeMap::new();
    for (k, v) in section {
        out.insert(k.clone(), v.clone().unwrap_or_default());
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn conf(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }

    fn body_bytes(req: &reqwest::Request) -> &[u8] {
        req.body().and_then(|b| b.as_bytes()).unwrap_or(&[])
    }

    #[test]
    fn factory_enables_valid_providers_only() {
        let sc = Notifier::new(&conf(&[
            ("provider", "ServerChan"),
            ("url", "https://sctapi.ftqq.com/KEY.send"),
        ]));
        assert!(!sc.is_disabled());
        assert_eq!(sc.provider, ProviderKind::ServerChan);

        let qmsg = Notifier::new(&conf(&[
            ("provider", "Qmsg"),
            ("url", "https://qmsg.zendee.cn/send/KEY"),
        ]));
        assert!(!qmsg.is_disabled());

        let bark = Notifier::new(&conf(&[
            ("provider", "Bark"),
            ("url", "https://api.day.app/KEY/"),
        ]));
        assert!(!bark.is_disabled());

        let tg = Notifier::new(&conf(&[
            ("provider", "Telegram"),
            ("url", "https://api.telegram.org/botTOKEN/sendMessage"),
            ("tg_chat_id", "-100123"),
        ]));
        assert!(!tg.is_disabled());
        assert_eq!(tg.tg_chat_id, "-100123");
    }

    #[test]
    fn factory_disables_missing_or_invalid_config() {
        // url empty -> disabled for ServerChan, Qmsg, Bark
        for p in ["ServerChan", "Qmsg", "Bark"] {
            assert!(Notifier::new(&conf(&[("provider", p)])).is_disabled());
            assert!(Notifier::new(&conf(&[("provider", p), ("url", "")])).is_disabled());
        }
        // Telegram needs both url and tg_chat_id
        assert!(Notifier::new(&conf(&[
            ("provider", "Telegram"),
            ("url", "https://api.telegram.org/botT/sendMessage")
        ]))
        .is_disabled());
        assert!(Notifier::new(&conf(&[
            ("provider", "Telegram"),
            ("tg_chat_id", "123")
        ]))
        .is_disabled());
        // Case-sensitive provider names
        assert!(Notifier::new(&conf(&[("provider", "serverchan"), ("url", "https://x")]))
            .is_disabled());
        assert!(Notifier::new(&conf(&[("provider", "Unknown"), ("url", "https://x")]))
            .is_disabled());
        // Non-empty conf missing provider -> KeyError branch -> disabled
        assert!(Notifier::new(&conf(&[("url", "https://x")])).is_disabled());
        assert!(Notifier::new(&conf(&[("provider", "")])).is_disabled());
    }

    #[test]
    fn serverchan_builds_json_with_charset_header() {
        let n = Notifier::new(&conf(&[
            ("provider", "ServerChan"),
            ("url", "https://sctapi.ftqq.com/KEY.send"),
        ]));
        let msg = "标题\n正文 & 100%";
        let req = n.build_request(msg).unwrap().unwrap();
        assert_eq!(req.method(), reqwest::Method::POST);
        assert_eq!(req.url().as_str(), "https://sctapi.ftqq.com/KEY.send");
        assert_eq!(
            req.headers().get(CONTENT_TYPE).unwrap().to_str().unwrap(),
            "application/json;charset=utf-8"
        );
        assert_eq!(req.headers().get_all(CONTENT_TYPE).iter().count(), 1);
        let body: Value = serde_json::from_slice(body_bytes(&req)).unwrap();
        assert_eq!(body, json!({"text": msg, "desp": msg}));
        assert!(req.url().query().is_none());
    }

    #[test]
    fn qmsg_and_bark_put_message_in_query_not_body() {
        let msg = "chaoxing : 完成 100% & <ok>";
        let qmsg = Notifier::new(&conf(&[
            ("provider", "Qmsg"),
            ("url", "https://qmsg.zendee.cn/send/KEY?source=test"),
        ]));
        let req = qmsg.build_request(msg).unwrap().unwrap();
        assert_eq!(req.method(), reqwest::Method::POST);
        assert_eq!(
            req.headers().get(CONTENT_TYPE).unwrap().to_str().unwrap(),
            "application/json;charset=utf-8"
        );
        let pairs: Vec<(String, String)> = req.url().query_pairs().into_owned().collect();
        assert_eq!(
            pairs,
            vec![
                ("source".to_string(), "test".to_string()),
                ("msg".to_string(), msg.to_string())
            ]
        );
        assert!(body_bytes(&req).is_empty());

        let bark = Notifier::new(&conf(&[
            ("provider", "Bark"),
            ("url", "https://api.day.app/KEY/"),
        ]));
        let req = bark.build_request(msg).unwrap().unwrap();
        let pairs: Vec<(String, String)> = req.url().query_pairs().into_owned().collect();
        assert_eq!(pairs, vec![("body".to_string(), msg.to_string())]);
        assert!(body_bytes(&req).is_empty());
        // Bark has no explicit Content-Type header
        assert!(req.headers().get(CONTENT_TYPE).is_none());
    }

    #[test]
    fn telegram_builds_form_with_chat_id_and_html_parse_mode() {
        let n = Notifier::new(&conf(&[
            ("provider", "Telegram"),
            ("url", "https://api.telegram.org/botTOKEN/sendMessage"),
            ("tg_chat_id", "123456"),
        ]));
        let msg = "出现错误 ValueError: a < b & c\n换行";
        let req = n.build_request(msg).unwrap().unwrap();
        assert_eq!(req.method(), reqwest::Method::POST);
        assert_eq!(
            req.headers().get(CONTENT_TYPE).unwrap().to_str().unwrap(),
            "application/x-www-form-urlencoded"
        );
        let raw = std::str::from_utf8(body_bytes(&req)).unwrap();
        assert!(raw.contains("chat_id=123456"));
        assert!(raw.contains("parse_mode=HTML"));
        assert!(!raw.contains(' ')); // form encoding never leaves literal spaces
        // Parse form body back via url::form_urlencoded semantics (through Url query)
        let base = format!("https://example.test/?{raw}");
        let u = reqwest::Url::parse(&base).unwrap();
        let map: std::collections::HashMap<String, String> =
            u.query_pairs().into_owned().collect();
        assert_eq!(map.get("chat_id").map(String::as_str), Some("123456"));
        assert_eq!(map.get("text").map(String::as_str), Some(msg));
        assert_eq!(map.get("parse_mode").map(String::as_str), Some("HTML"));
    }

    #[tokio::test]
    async fn disabled_and_default_send_return_false_without_network() {
        let disabled = Notifier::new(&conf(&[("provider", "ServerChan")]));
        assert!(!disabled.send("", "test").await);

        let default = Notifier::new(&conf(&[("provider", "DefaultNotification")]));
        assert!(!default.send("", "test").await);

        let custom_title = Notifier::new(&conf(&[
            ("provider", "Bark"),
            ("url", "http://127.0.0.1:1/unreachable"),
        ]));
        // Connection refused to loopback port 1 -> false, not panic/err propagation
        assert!(!custom_title.send("标题", "内容").await);
    }

    #[test]
    fn load_notification_section_reads_from_ini_file() {
        let dir = std::env::temp_dir().join(format!("cx_notif_{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let ini_path = dir.join("config.ini");
        std::fs::write(
            &ini_path,
            "[Notification]\nignored=1\n[notification]\nProvider = ServerChan\nurl = https://example.com/k.send\n",
        )
        .unwrap();
        let section = load_notification_section(ini_path.to_str().unwrap()).unwrap();
        assert_eq!(section.get("provider").map(String::as_str), Some("ServerChan"));
        assert_eq!(
            section.get("url").map(String::as_str),
            Some("https://example.com/k.send")
        );
        assert!(section.get("Provider").is_none());

        assert!(load_notification_section(
            dir.join("nonexistent.ini").to_str().unwrap()
        )
        .is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
