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
    pub cookies_path: PathBuf,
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
    pub fn new(cookies_path: PathBuf) -> anyhow::Result<Self> {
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
            cookies_path,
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

    pub fn load_cookies_from_file(&self) {
        let parsed = Self::parse_cookie_file(&self.cookies_path);
        if !parsed.is_empty() {
            self.apply_flat_cookies(&parsed);
            let mut fc = self.flat_cookies.write().unwrap();
            for (k, v) in parsed {
                fc.insert(k, v);
            }
        }
    }

    pub fn parse_cookie_file(path: &Path) -> HashMap<String, String> {
        let mut map = HashMap::new();
        if let Ok(content) = std::fs::read_to_string(path) {
            for item in content.trim().split(';') {
                let item = item.trim();
                if item.is_empty() {
                    continue;
                }
                if let Some((k, v)) = item.split_once('=') {
                    map.insert(k.to_string(), v.to_string());
                }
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

    pub async fn save_cookies(&self) {
        // Also pull jar cookies from main domains so redirect-set cookies are included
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
        *self.flat_cookies.write().unwrap() = merged.clone();
        let text = merged
            .iter()
            .map(|(k, v)| format!("{k}={v}"))
            .collect::<Vec<_>>()
            .join(";");
        if let Some(parent) = self.cookies_path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let _ = std::fs::write(&self.cookies_path, text);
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
