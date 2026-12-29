use crate::cipher::md5_hex;
use reqwest::cookie::CookieStore;
use reqwest::{Method, StatusCode};
use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};

pub const USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/118.0.0.0 Safari/537.36";
pub const VIDEO_REFERER: &str = "https://mooc1.chaoxing.com/ananas/modules/video/index.html?v=2025-0725-1842";
pub const AUDIO_REFERER: &str = "https://mooc1.chaoxing.com/ananas/modules/audio/index_new.html?v=2025-0725-1842";
pub const LIVE_REFERER: &str = "https://mooc1.chaoxing.com/ananas/modules/live/index.html?v=2022-1214-1139";

#[derive(Debug, Clone)]
pub struct HttpResp {
    pub status: u16,
    pub text: String,
}

impl HttpResp {
    pub fn ok(&self) -> bool {
        self.status < 400
    }
    pub fn json(&self) -> anyhow::Result<serde_json::Value> {
        Ok(serde_json::from_str(&self.text)?)
    }
}

pub struct Chaoxing {
    pub http: reqwest::Client,
    pub jar: Arc<reqwest::cookie::Jar>,
    pub config_path: RwLock<PathBuf>,
    pub flat_cookies: RwLock<HashMap<String, String>>,
    pub username: RwLock<String>,
    pub password: RwLock<String>,
    pub rate_limiter: tokio::sync::Mutex<Option<Instant>>,
    pub video_log_limiter: tokio::sync::Mutex<Option<Instant>>,
    pub relogin_lock: tokio::sync::Mutex<()>,
}

pub fn default_headers_map() -> HeaderMap {
    let mut h = HeaderMap::new();
    h.insert("User-Agent", HeaderValue::from_static(USER_AGENT));
    h.insert("sec-ch-ua", HeaderValue::from_static("\"Chromium\";v=\"118\", \"Google Chrome\";v=\"118\", \"Not=A?Brand\";v=\"99\""));
    h.insert("sec-ch-ua-mobile", HeaderValue::from_static("?0"));
    h.insert("sec-ch-ua-platform", HeaderValue::from_static("\"Windows\""));
    h
}

impl Chaoxing {
    pub fn new(config_path: PathBuf) -> anyhow::Result<Self> {
        let jar = Arc::new(reqwest::cookie::Jar::default());
        let mut default_headers = default_headers_map();
        default_headers.insert("Accept", HeaderValue::from_static("*/*"));
        let http = reqwest::Client::builder()
            .default_headers(default_headers)
            .cookie_provider(jar.clone())
            .connect_timeout(Duration::from_secs(8))
            .timeout(Duration::from_secs(20))
            .redirect(reqwest::redirect::Policy::limited(10))
            .build()?;
        Ok(Self {
            http,
            jar,
            config_path: RwLock::new(config_path),
            flat_cookies: RwLock::new(HashMap::new()),
            username: RwLock::new(String::new()),
            password: RwLock::new(String::new()),
            rate_limiter: tokio::sync::Mutex::new(None),
            video_log_limiter: tokio::sync::Mutex::new(None),
            relogin_lock: tokio::sync::Mutex::new(()),
        })
    }

    pub fn set_credentials(&self, username: &str, password: &str) {
        *self.username.write().unwrap() = username.trim().to_string();
        *self.password.write().unwrap() = password.trim().to_string();
    }

    pub fn has_credentials(&self) -> bool {
        !self.username.read().unwrap().is_empty() && !self.password.read().unwrap().is_empty()
    }

    pub fn set_cookies_str(&self, raw: &str) {
        let parsed = Self::parse_cookie_str(raw);
        if !parsed.is_empty() {
            self.apply_flat_cookies(&parsed);
            let mut fc = self.flat_cookies.write().unwrap();
            for (k, v) in parsed {
                fc.insert(k, v);
            }
        }
    }

    pub fn set_config_path(&self, path: PathBuf) {
        *self.config_path.write().unwrap() = path;
    }

    pub fn config_file_path(&self) -> PathBuf {
        self.config_path.read().unwrap().clone()
    }

    pub fn load_cookies_from_config(&self) {
        let mut defaults = configparser::ini::IniDefault::default();
        defaults.enable_inline_comments = false;
        let mut ini = configparser::ini::Ini::new_from_defaults(defaults);
        if let Ok(text) = std::fs::read_to_string(self.config_file_path()) {
            let clean = text.trim_start_matches('\u{feff}').to_string();
            if ini.read(clean).is_ok() {
                if let Some(raw) = ini.get("common", "cookies") {
                    self.set_cookies_str(&raw);
                }
            }
        }
    }

    /// One-time migration: absorb a legacy `cookies.txt` sitting next to `config.ini`.
    pub fn migrate_legacy_cookie_file(&self) {
        let cfg_path = self.config_file_path();
        let legacy = cfg_path
            .parent()
            .unwrap_or_else(|| Path::new("."))
            .join("cookies.txt");
        if let Ok(text) = std::fs::read_to_string(&legacy) {
            self.set_cookies_str(&text);
            if !self.flat_cookies.read().unwrap().is_empty() {
                self.save_cookies_to_config();
                let _ = std::fs::remove_file(&legacy);
            }
        }
    }

    pub fn parse_cookie_str(raw: &str) -> HashMap<String, String> {
        let mut map = HashMap::new();
        let trimmed = raw.trim().trim_start_matches('\u{feff}').trim();
        // Also accept a JSON object (e.g. copied from a browser devtools script).
        if trimmed.starts_with('{') {
            if let Ok(serde_json::Value::Object(obj)) = serde_json::from_str::<serde_json::Value>(trimmed) {
                for (k, v) in obj {
                    if let Some(s) = v.as_str() {
                        map.insert(k, s.to_string());
                    }
                }
                return map;
            }
        }
        for item in trimmed.split(';') {
            let item = item.trim();
            if item.is_empty() {
                continue;
            }
            if let Some((k, v)) = item.split_once('=') {
                map.insert(k.trim().to_string(), v.trim().to_string());
            }
        }
        map
    }

    fn apply_flat_cookies(&self, map: &HashMap<String, String>) {
        // Make cookies visible across all chaoxing subdomains (matches Python domain-less dict cookies)
        for (k, v) in map {
            if k.is_empty() {
                continue;
            }
            let set_cookie = format!("{k}={v}; Domain=.chaoxing.com; Path=/");
            if let Ok(u) = reqwest::Url::parse("https://mooc1.chaoxing.com/") {
                self.jar.add_cookie_str(&set_cookie, &u);
            }
        }
    }

    fn capture_set_cookies(&self, headers: &HeaderMap) {
        let mut fc = self.flat_cookies.write().unwrap();
        for hv in headers.get_all(reqwest::header::SET_COOKIE).iter() {
            if let Ok(s) = hv.to_str() {
                if let Some(pair) = s.split(';').next() {
                    if let Some((k, v)) = pair.trim().split_once('=') {
                        if !k.is_empty() {
                            fc.insert(k.to_string(), v.to_string());
                        }
                    }
                }
            }
        }
    }

    pub fn cookie_string(&self) -> String {
        let mut merged: HashMap<String, String> = self.flat_cookies.read().unwrap().clone();
        for u in [
            "https://mooc1.chaoxing.com/",
            "https://mooc2-ans.chaoxing.com/",
            "https://passport2.chaoxing.com/",
            "https://i.chaoxing.com/",
            "https://zhibo.chaoxing.com/",
        ] {
            if let Ok(url) = reqwest::Url::parse(u) {
                if let Some(val) = self.jar.cookies(&url) {
                    if let Ok(s) = val.to_str() {
                        for part in s.split(';') {
                            if let Some((k, v)) = part.trim().split_once('=') {
                                if !k.is_empty() {
                                    merged.insert(k.to_string(), v.to_string());
                                }
                            }
                        }
                    }
                }
            }
        }
        let mut pairs: Vec<String> = merged.iter().map(|(k, v)| format!("{k}={v}")).collect();
        pairs.sort();
        pairs.join(";")
    }

    /// Persist merged cookies into `cookies=` under `[common]` in `config.ini`,
    /// preserving all other sections, keys and comments in the file.
    pub fn save_cookies_to_config(&self) {
        let text = self.cookie_string();
        if text.is_empty() {
            return;
        }
        if write_cookie_line(&self.config_file_path(), &text).is_ok() {
            crate::emit_event(crate::runner::AppEvent::CookiesUpdated { cookies: text });
        }
    }

    pub fn get_cookie(&self, name: &str) -> Option<String> {
        let map = self.flat_cookies.read().unwrap();
        map.get(name).cloned().filter(|s| !s.is_empty())
    }

    pub fn get_fid(&self) -> String {
        self.get_cookie("fid").unwrap_or_else(|| "1024".to_string())
    }

    pub fn get_uid(&self) -> anyhow::Result<String> {
        self.get_cookie("_uid")
            .or_else(|| self.get_cookie("UID"))
            .ok_or_else(|| anyhow::anyhow!("Cannot get uid !"))
    }

    pub async fn limit_rate(&self, min_interval_secs: f64, random_extra_max: f64) {
        let mut guard = self.rate_limiter.lock().await;
        let mut wait = 0.0f64;
        if let Some(last) = *guard {
            let elapsed = last.elapsed().as_secs_f64();
            if elapsed < min_interval_secs {
                wait = min_interval_secs - elapsed;
            }
        }
        if random_extra_max > 0.0 {
            let extra: f64 = rand::random::<f64>() * random_extra_max;
            wait += extra;
        }
        *guard = Some(Instant::now() + Duration::from_secs_f64(wait));
        if wait > 0.0 {
            tokio::time::sleep(Duration::from_secs_f64(wait)).await;
        }
    }

    pub async fn limit_video_log(&self, min_interval_secs: f64, random_extra_max: f64) {
        let mut guard = self.video_log_limiter.lock().await;
        let mut wait = 0.0f64;
        if let Some(last) = *guard {
            let elapsed = last.elapsed().as_secs_f64();
            if elapsed < min_interval_secs {
                wait = min_interval_secs - elapsed;
            }
        }
        if random_extra_max > 0.0 {
            wait += rand::random::<f64>() * random_extra_max;
        }
        *guard = Some(Instant::now() + Duration::from_secs_f64(wait));
        if wait > 0.0 {
            tokio::time::sleep(Duration::from_secs_f64(wait)).await;
        }
    }

    async fn send(
        &self,
        method: Method,
        url: &str,
        query: &[(String, String)],
        form: Option<&[(String, String)]>,
        json_body: Option<&serde_json::Value>,
        headers: &[(&str, &str)],
        timeout_secs: u64,
    ) -> anyhow::Result<HttpResp> {
        // Sync flat cookies into jar first
        let fc = self.flat_cookies.read().unwrap().clone();
        self.apply_flat_cookies(&fc);

        let mut hm = HeaderMap::new();
        for (k, v) in headers {
            if let (Ok(hn), Ok(hv)) = (HeaderName::from_bytes(k.as_bytes()), HeaderValue::from_str(v)) {
                hm.insert(hn, hv);
            }
        }

        let max_attempts = 3u32;
        let mut last_err: Option<anyhow::Error> = None;
        for attempt in 0..max_attempts {
            let mut builder = self
                .http
                .request(method.clone(), url)
                .headers(hm.clone())
                .timeout(Duration::from_secs(timeout_secs));
            if !query.is_empty() {
                builder = builder.query(query);
            }
            if let Some(f) = form {
                builder = builder.form(f);
            }
            if let Some(j) = json_body {
                builder = builder.json(j);
            }
            match builder.send().await {
                Ok(resp) => {
                    let status = resp.status().as_u16();
                    let hdrs = resp.headers().clone();
                    self.capture_set_cookies(&hdrs);
                    match resp.text().await {
                        Ok(text) => return Ok(HttpResp { status, text }),
                        Err(e) => {
                            last_err = Some(e.into());
                        }
                    }
                }
                Err(e) => {
                    last_err = Some(e.into());
                }
            }
            if attempt + 1 < max_attempts {
                tokio::time::sleep(Duration::from_millis(300 * (1 << attempt))).await;
            }
        }
        Err(last_err.unwrap_or_else(|| anyhow::anyhow!("request failed")))
    }

    pub async fn get(
        &self,
        url: &str,
        query: &[(String, String)],
        headers: &[(&str, &str)],
        timeout_secs: u64,
    ) -> anyhow::Result<HttpResp> {
        self.send(Method::GET, url, query, None, None, headers, timeout_secs)
            .await
    }

    pub async fn post_form(
        &self,
        url: &str,
        query: &[(String, String)],
        form: &[(String, String)],
        headers: &[(&str, &str)],
        timeout_secs: u64,
    ) -> anyhow::Result<HttpResp> {
        self.send(Method::POST, url, query, Some(form), None, headers, timeout_secs)
            .await
    }

    pub async fn post_json(
        &self,
        url: &str,
        body: &serde_json::Value,
        headers: &[(&str, &str)],
        timeout_secs: u64,
    ) -> anyhow::Result<HttpResp> {
        self.send(Method::POST, url, &[], None, Some(body), headers, timeout_secs)
            .await
    }

    pub async fn post_raw_body(
        &self,
        url: &str,
        body: Vec<u8>,
        headers: &[(&str, &str)],
        timeout_secs: u64,
    ) -> anyhow::Result<HttpResp> {
        // Used for custom encodings / JSON strings if needed
        self.send_raw(Method::POST, url, body, headers, timeout_secs).await
    }

    async fn send_raw(
        &self,
        method: Method,
        url: &str,
        body: Vec<u8>,
        headers: &[(&str, &str)],
        timeout_secs: u64,
    ) -> anyhow::Result<HttpResp> {
        let mut hm = HeaderMap::new();
        for (k, v) in headers {
            if let (Ok(hn), Ok(hv)) = (HeaderName::from_bytes(k.as_bytes()), HeaderValue::from_str(v)) {
                hm.insert(hn, hv);
            }
        }
        let resp = self
            .http
            .request(method, url)
            .headers(hm)
            .timeout(Duration::from_secs(timeout_secs))
            .body(body)
            .send()
            .await?;
        let status = resp.status();
        self.capture_set_cookies(resp.headers());
        let text = resp.text().await?;
        Ok(HttpResp {
            status: status.as_u16(),
            text,
        })
    }

    pub fn is_forbidden(status: u16) -> bool {
        status == StatusCode::FORBIDDEN.as_u16()
    }

    pub fn enc_md5(preimage: &str) -> String {
        md5_hex(preimage)
    }
}

pub fn kv(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
    pairs
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect()
}

/// Replace or insert `cookies=<value>` under `[common]` without touching other lines.
pub fn write_cookie_line(path: &Path, value: &str) -> std::io::Result<()> {
    let existing = std::fs::read_to_string(path).unwrap_or_default();
    if existing.trim().is_empty() {
        let content = format!("[common]\ncookies={value}\n");
        return write_atomic(path, &content);
    }

    let mut out: Vec<String> = Vec::new();
    let mut in_common = false;
    let mut common_seen = false;
    let mut replaced = false;

    for line in existing.lines() {
        let t = line.trim();
        let is_section = t.starts_with('[') && t.contains(']');
        if is_section {
            if in_common && !replaced {
                let mut blank_tail = Vec::new();
                while out.last().map(|l| l.trim().is_empty()).unwrap_or(false) {
                    blank_tail.push(out.pop().unwrap());
                }
                out.push(format!("cookies={value}"));
                blank_tail.reverse();
                out.extend(blank_tail);
                replaced = true;
            }
            let section_name = t.trim_start_matches('[').split(']').next().unwrap_or("").trim();
            in_common = section_name.eq_ignore_ascii_case("common");
            if in_common {
                common_seen = true;
            }
            out.push(line.to_string());
            continue;
        }

        let is_cookies_key = if in_common {
            line.split_once('=')
                .map(|(k, _)| k.trim().eq_ignore_ascii_case("cookies"))
                .unwrap_or(false)
        } else {
            false
        };
        if is_cookies_key && !replaced {
            out.push(format!("cookies={value}"));
            replaced = true;
        } else {
            out.push(line.to_string());
        }
    }

    if !replaced {
        if common_seen {
            out.push(format!("cookies={value}"));
        } else {
            if !out.is_empty() && !out.last().unwrap().trim().is_empty() {
                out.push(String::new());
            }
            out.push("[common]".to_string());
            out.push(format!("cookies={value}"));
        }
    }

    write_atomic(path, &(out.join("\n") + "\n"))
}

fn write_atomic(path: &Path, content: &str) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let tmp = path.with_extension("ini.tmp");
    std::fs::write(&tmp, content)?;
    std::fs::rename(&tmp, path)
}

#[cfg(test)]
mod cookie_store_tests {
    use super::*;

    #[test]
    fn parse_cookie_str_supports_semicolon_and_json() {
        let m = Chaoxing::parse_cookie_str("_uid=123; vc3=abc ; empty= ");
        assert_eq!(m.get("_uid").map(|s| s.as_str()), Some("123"));
        assert_eq!(m.get("vc3").map(|s| s.as_str()), Some("abc"));
        assert_eq!(m.get("empty").map(|s| s.as_str()), Some(""));

        let bom = Chaoxing::parse_cookie_str("\u{feff}_uid=777; vc3=x");
        assert_eq!(bom.get("_uid").map(|s| s.as_str()), Some("777"));

        let j = Chaoxing::parse_cookie_str(r#"{"_uid":"456","fid":"1024"}"#);
        assert_eq!(j.get("_uid").map(|s| s.as_str()), Some("456"));
        assert_eq!(j.get("fid").map(|s| s.as_str()), Some("1024"));
    }

    #[test]
    fn write_cookie_line_preserves_other_sections_comments_and_updates_in_place() {
        let dir = std::env::temp_dir().join(format!("cx_cookie_line_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let ini = dir.join("config.ini");

        // 1. Create from nothing
        write_cookie_line(&ini, "a=1;b=2").unwrap();
        let text1 = std::fs::read_to_string(&ini).unwrap();
        assert!(text1.contains("[common]\ncookies=a=1;b=2"));

        // 2. Insert into existing [common] while keeping comments and following sections
        std::fs::write(&ini, "; my comment\n[common]\nusername=u1\npassword=p1\n\n[tiku]\nkey=sk-xxx\n").unwrap();
        write_cookie_line(&ini, "_uid=9").unwrap();
        let text2 = std::fs::read_to_string(&ini).unwrap();
        assert!(text2.starts_with("; my comment\n[common]\nusername=u1\npassword=p1\ncookies=_uid=9\n"), "ACTUAL:\n{}", text2);
        assert!(text2.contains("[tiku]\nkey=sk-xxx"));
        assert_eq!(text2.matches("cookies=").count(), 1);

        // 3. Replace existing cookie line without duplicating
        write_cookie_line(&ini, "_uid=10").unwrap();
        let text3 = std::fs::read_to_string(&ini).unwrap();
        assert!(text3.contains("cookies=_uid=10\n"));
        assert!(!text3.contains("cookies=_uid=9\n"));
        assert_eq!(text3.matches("cookies=").count(), 1);

        // 4. INI roundtrip via AppConfig reads cookies cleanly
        let cfg = crate::config::AppConfig::load_from_file(&ini).unwrap();
        assert_eq!(cfg.common.cookies, "_uid=10");

        std::fs::remove_dir_all(&dir).ok();
    }
}
