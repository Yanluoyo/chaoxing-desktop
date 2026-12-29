use super::{default_false_list, default_true_list, Provider, Question};
use crate::models::{py_str, value_truthy};
use anyhow::{anyhow, Result};
use async_trait::async_trait;
use rand::seq::SliceRandom;
use regex::Regex;
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, LazyLock, RwLock};
use std::time::{Duration, Instant};
use tokio::sync::Mutex;

// ============================================================================
// Shared helpers
// ============================================================================

const TEST_LLM_USER_PROMPT: &str = "你好，请回答：1+1 等于几？只回答数字。";
const FEEDBACK_GUIDE: &str = "你上一次作答的章节检测中有以下题目回答错误，请根据题目与正确答案仔细思考错因，纠正你的判断，本次作答务必保证每道题都正确：";

fn conf_string_list(
    conf: &BTreeMap<String, String>,
    key: &str,
    fallback: fn() -> Vec<String>,
) -> Vec<String> {
    conf.get(key)
        .map(|s| s.split(',').map(|x| x.to_string()).collect())
        .unwrap_or_else(fallback)
}

fn conf_true_list(conf: &BTreeMap<String, String>) -> Vec<String> {
    conf_string_list(conf, "true_list", default_true_list)
}

fn conf_false_list(conf: &BTreeMap<String, String>) -> Vec<String> {
    conf_string_list(conf, "false_list", default_false_list)
}

fn secs_duration(secs: f64) -> Duration {
    if secs.is_finite() && secs > 0.0 {
        Duration::from_secs_f64(secs)
    } else {
        Duration::ZERO
    }
}

fn last_chars(s: &str, n: usize) -> String {
    let chars: Vec<char> = s.chars().collect();
    chars[chars.len().saturating_sub(n)..].iter().collect()
}

fn build_http_client(
    timeout: Option<Duration>,
    danger_accept_invalid_certs: bool,
    proxy: &str,
) -> reqwest::Client {
    let mut builder =
        reqwest::Client::builder().danger_accept_invalid_certs(danger_accept_invalid_certs);
    if let Some(t) = timeout {
        builder = builder.timeout(t);
    }
    if !proxy.trim().is_empty() {
        match reqwest::Proxy::all(proxy) {
            Ok(p) => builder = builder.proxy(p),
            Err(e) => log::warn!("无效的 http_proxy 配置 {proxy}: {e}"),
        }
    }
    builder.build().unwrap_or_else(|_| reqwest::Client::new())
}

/// `int(x)`-like coercion used by a few JSON endpoints.
fn json_to_i64(v: &Value) -> Option<i64> {
    match v {
        Value::Number(n) => n.as_i64().or_else(|| n.as_f64().map(|f| f as i64)),
        Value::String(s) => s.trim().parse::<i64>().ok(),
        _ => None,
    }
}

// ============================================================================
// 1. TikuYanxi (言溪题库)
// ============================================================================

const YANXI_API: &str = "https://tk.enncy.cn/query";

struct YanxiState {
    token_index: usize,
    times: f64,
}

pub struct YanxiProvider {
    client: reqwest::Client,
    tokens: Vec<String>,
    state: Mutex<YanxiState>,
    disabled: bool,
    query_retry_times: u32,
    retry_backoff: f64,
    true_list: Vec<String>,
    false_list: Vec<String>,
}

struct YanxiParsed {
    code: i64,
    data: Option<Map<String, Value>>,
    message: String,
}

fn parse_yanxi_response(status: u16, body: &str) -> Option<YanxiParsed> {
    if status != 200 {
        return None;
    }
    let root: Value = serde_json::from_str(body).ok()?;
    let obj = root.as_object()?;

    let raw_code = obj.get("code").cloned().unwrap_or_else(|| json!(0));
    let code: i64 = match &raw_code {
        Value::String(s) => s.trim().parse::<i64>().ok()?,
        Value::Number(n) => n.as_i64()?,
        _ => return None, // bool, null, array, object, float are all rejected
    };

    let data = match obj.get("data") {
        None | Some(Value::Null) => None,
        Some(v) => Some(v.as_object()?.clone()),
    };

    let message = match obj.get("message") {
        None => String::new(),
        Some(Value::String(s)) => s.clone(),
        Some(other) => py_str(other),
    };

    Some(YanxiParsed {
        code,
        data,
        message,
    })
}

impl YanxiProvider {
    pub fn new(conf: &BTreeMap<String, String>) -> Result<Self> {
        // Python splits by ',' without stripping items.
        let raw_tokens = conf.get("tokens").cloned().unwrap_or_default();
        let tokens: Vec<String> = raw_tokens.split(',').map(|s| s.to_string()).collect();
        let disabled = raw_tokens.trim().is_empty() || tokens.iter().all(|t| t.trim().is_empty());
        Ok(Self {
            client: build_http_client(Some(Duration::from_secs(30)), true, ""),
            tokens,
            state: Mutex::new(YanxiState {
                token_index: 0,
                times: 100.0,
            }),
            disabled,
            query_retry_times: 3,
            retry_backoff: 1.5,
            true_list: conf_true_list(conf),
            false_list: conf_false_list(conf),
        })
    }

    async fn current_token(&self) -> Result<String> {
        let st = self.state.lock().await;
        if st.token_index >= self.tokens.len() {
            return Err(anyhow!("{} TOKEN 已用完, 请更换", self.name()));
        }
        Ok(self.tokens[st.token_index].clone())
    }

    async fn query_inner(&self, q: &Question) -> Result<Option<String>> {
        'outer: loop {
            for attempt in 1..=self.query_retry_times {
                let token = self.current_token().await?;
                let req_res = self
                    .client
                    .get(YANXI_API)
                    .query(&[("question", q.title.as_str()), ("token", token.as_str())])
                    .send()
                    .await;

                let resp = match req_res {
                    Ok(r) => r,
                    Err(e) => {
                        log::error!(
                            "{}查询异常 ({attempt}/{}): {e}",
                            self.name(),
                            self.query_retry_times
                        );
                        if attempt < self.query_retry_times {
                            let secs = self.retry_backoff * f64::from(attempt);
                            log::warn!(
                                "{}查询异常，{secs:.1}s 后重试 ({attempt}/{})",
                                self.name(),
                                self.query_retry_times
                            );
                            tokio::time::sleep(secs_duration(secs)).await;
                            continue;
                        }
                        return Ok(None);
                    }
                };

                let status = resp.status().as_u16();
                let body = match resp.text().await {
                    Ok(t) => t,
                    Err(e) => {
                        log::error!("{}读取响应失败: {e}", self.name());
                        if attempt < self.query_retry_times {
                            tokio::time::sleep(secs_duration(
                                self.retry_backoff * f64::from(attempt),
                            ))
                            .await;
                            continue;
                        }
                        return Ok(None);
                    }
                };

                let parsed = match parse_yanxi_response(status, &body) {
                    Some(p) => p,
                    None => {
                        if status == 401 || status == 403 {
                            log::error!("{}鉴权失败(状态码 {status}), 放弃本次查询", self.name());
                            return Ok(None);
                        }
                        if attempt < self.query_retry_times {
                            let secs = self.retry_backoff * f64::from(attempt);
                            log::warn!(
                                "{}响应异常，{secs:.1}s 后重试 ({attempt}/{})",
                                self.name(),
                                self.query_retry_times
                            );
                            tokio::time::sleep(secs_duration(secs)).await;
                            continue;
                        }
                        return Ok(None);
                    }
                };

                if parsed.code == 0 {
                    let answer_text = match parsed.data.as_ref().and_then(|d| d.get("answer")) {
                        Some(v) if value_truthy(v) => py_str(v),
                        _ => String::new(),
                    };
                    let times_zero = {
                        let mut st = self.state.lock().await;
                        if st.times == 0.0 || answer_text.contains("次数不足") {
                            st.token_index += 1;
                            true
                        } else {
                            false
                        }
                    };
                    if times_zero {
                        // Validate the new token exists (mirrors PermissionError from load_token).
                        self.current_token().await?;
                        log::info!("TOKEN查询次数不足, 将会更换并重新搜题");
                        continue 'outer;
                    }
                    let local_times = self.state.lock().await.times;
                    let remaining = parsed
                        .data
                        .as_ref()
                        .and_then(|d| d.get("times"))
                        .map(py_str)
                        .unwrap_or_else(|| format!("{local_times}(仅参考)"));
                    log::error!(
                        "{}查询失败:\n\t剩余查询数{remaining}\n\t消息:{}",
                        self.name(),
                        parsed.message
                    );
                    return Ok(None);
                }

                // code != 0 -> success
                let empty_data = Map::new();
                let data = parsed.data.as_ref().unwrap_or(&empty_data);
                if let Some(times_val) = data.get("times").filter(|v| !v.is_null()) {
                    if let Some(t) = times_val
                        .as_f64()
                        .or_else(|| times_val.as_str().and_then(|s| s.parse::<f64>().ok()))
                    {
                        self.state.lock().await.times = t;
                    }
                }
                let answer = data.get("answer");
                match answer {
                    None | Some(Value::Null) => {
                        log::info!("{}未命中: {}", self.name(), parsed.message);
                        return Ok(None);
                    }
                    Some(v) => {
                        let text = py_str(v);
                        let trimmed = text.trim();
                        if trimmed.is_empty() {
                            log::info!("{}未命中: {}", self.name(), parsed.message);
                            return Ok(None);
                        }
                        return Ok(Some(trimmed.to_string()));
                    }
                }
            }
            return Ok(None);
        }
    }
}

#[async_trait]
impl Provider for YanxiProvider {
    fn name(&self) -> &str {
        "言溪题库"
    }

    fn is_disabled(&self) -> bool {
        self.disabled
    }

    fn true_list(&self) -> Vec<String> {
        self.true_list.clone()
    }

    fn false_list(&self) -> Vec<String> {
        self.false_list.clone()
    }

    async fn query_one(&self, q: &Question) -> Result<Option<String>> {
        if self.disabled {
            return Ok(None);
        }
        self.query_inner(q).await
    }
}

// ============================================================================
// 2. TikuGo (GO题 / 网课小工具题库)
// ============================================================================

const GO_API: &str = "https://q.icodef.com/wyn-nb?v=4";

static GO_BRACKET_PREFIX_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^【[^】]+】\s*").unwrap());
static GO_SQUARE_PREFIX_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^\[[^\]]+\]\s*").unwrap());

pub struct GoProvider {
    client: reqwest::Client,
    authorization: String,
    min_interval: f64,
    retry_times: i64,
    retry_backoff: f64,
    last_request_time: Mutex<Option<Instant>>,
    true_list: Vec<String>,
    false_list: Vec<String>,
}

struct GoParsed {
    code: i64,
    answer: String,
    msg: String,
    is_throttled: bool,
}

fn parse_go_response(status: u16, body: &str) -> Option<GoParsed> {
    if status != 200 {
        return None;
    }
    let root: Value = serde_json::from_str(body).ok()?;
    let obj = root.as_object()?;
    let code_str = obj.get("code").map(py_str).unwrap_or_default();
    let code = code_str.trim().parse::<i64>().unwrap_or(0);
    let answer = obj
        .get("data")
        .map(py_str)
        .unwrap_or_default()
        .trim()
        .to_string();
    let msg = obj
        .get("msg")
        .map(py_str)
        .unwrap_or_default()
        .trim()
        .to_string();
    let raw_text = format!("{answer} {msg}");
    let is_throttled = ["流控限制", "速度太快", "并发限制", "忙不过来"]
        .iter()
        .any(|k| raw_text.contains(k));
    Some(GoParsed {
        code,
        answer,
        msg,
        is_throttled,
    })
}

fn go_candidate_titles(title: &str) -> Vec<String> {
    let candidates = [
        title.to_string(),
        GO_BRACKET_PREFIX_RE.replace(title, "").trim().to_string(),
        GO_SQUARE_PREFIX_RE.replace(title, "").trim().to_string(),
    ];
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for c in candidates {
        if !c.is_empty() && seen.insert(c.clone()) {
            out.push(c);
        }
    }
    out
}

fn valid_nonnegative_float(raw: Option<&String>, default: f64) -> f64 {
    raw.and_then(|s| s.trim().parse::<f64>().ok())
        .filter(|v| v.is_finite() && *v >= 0.0)
        .unwrap_or(default)
}

fn valid_min_int(raw: Option<&String>, min: i64, default: i64) -> i64 {
    raw.and_then(|s| s.trim().parse::<i64>().ok())
        .filter(|v| *v >= min)
        .unwrap_or(default)
}

impl GoProvider {
    pub fn new(conf: &BTreeMap<String, String>) -> Result<Self> {
        Ok(Self {
            client: build_http_client(Some(Duration::from_secs(15)), false, ""),
            authorization: conf.get("go_authorization").cloned().unwrap_or_default(),
            min_interval: valid_nonnegative_float(conf.get("go_min_interval"), 1.0),
            retry_times: valid_min_int(conf.get("go_retry_times"), 1, 3),
            retry_backoff: valid_nonnegative_float(conf.get("go_retry_backoff"), 1.2),
            last_request_time: Mutex::new(None),
            true_list: conf_true_list(conf),
            false_list: conf_false_list(conf),
        })
    }

    async fn request_question(&self, question: &str, attempt: i64) -> Option<reqwest::Response> {
        // Reserve a time slot under the lock, then sleep outside it (mirrors _sleep_for_next_request).
        let wait = {
            let mut last = self.last_request_time.lock().await;
            let now = Instant::now();
            let min_d = secs_duration(self.min_interval);
            let wait = match *last {
                Some(prev) => (prev + min_d).saturating_duration_since(now),
                None => Duration::ZERO,
            };
            *last = Some(now + wait);
            wait
        };
        if wait > Duration::ZERO {
            tokio::time::sleep(wait).await;
        }

        let res = self
            .client
            .post(GO_API)
            .header("Authorization", &self.authorization)
            .header("Content-Type", "application/x-www-form-urlencoded")
            .form(&[("question", question)])
            .send()
            .await;

        *self.last_request_time.lock().await = Some(Instant::now());
        match res {
            Ok(r) => Some(r),
            Err(e) => {
                log::error!(
                    "{}查询异常 ({attempt}/{}): {e}",
                    self.name(),
                    self.retry_times
                );
                None
            }
        }
    }

    async fn sleep_retry(&self, attempt: i64, reason: &str, include_min_interval: bool) {
        let backoff = self.retry_backoff * attempt as f64;
        let secs = if include_min_interval {
            self.min_interval.max(backoff)
        } else {
            backoff
        };
        log::warn!(
            "{}{reason}，{secs:.1}s 后重试 ({attempt}/{})",
            self.name(),
            self.retry_times
        );
        tokio::time::sleep(secs_duration(secs)).await;
    }

    async fn query_once(&self, question: &str) -> Option<String> {
        for attempt in 1..=self.retry_times {
            let resp = match self.request_question(question, attempt).await {
                Some(r) => r,
                None => {
                    if attempt < self.retry_times {
                        self.sleep_retry(attempt, "查询异常", true).await;
                        continue;
                    }
                    break;
                }
            };

            let status = resp.status().as_u16();
            let body = match resp.text().await {
                Ok(t) => t,
                Err(_) => return None,
            };
            let parsed = match parse_go_response(status, &body) {
                Some(p) => p,
                None => return None, // HTTP != 200 or non-JSON: no retry for this candidate title
            };

            if parsed.code != 1 {
                if parsed.is_throttled && attempt < self.retry_times {
                    self.sleep_retry(attempt, "触发流控", false).await;
                    continue;
                }
                log::info!(
                    "{}未命中或失败: {}",
                    self.name(),
                    if parsed.msg.is_empty() { "未知错误" } else { parsed.msg.as_str() }
                );
                return None;
            }

            if parsed.answer.is_empty() {
                return None;
            }

            if parsed.answer.contains("李恒雅") || parsed.msg.contains("李恒雅") {
                if parsed.is_throttled && attempt < self.retry_times {
                    self.sleep_retry(attempt, "命中流控提示", false).await;
                    continue;
                }
                return None;
            }

            return Some(parsed.answer);
        }
        None
    }
}

#[async_trait]
impl Provider for GoProvider {
    fn name(&self) -> &str {
        "GO题（网课小工具题库）"
    }

    fn is_disabled(&self) -> bool {
        false
    }

    fn true_list(&self) -> Vec<String> {
        self.true_list.clone()
    }

    fn false_list(&self) -> Vec<String> {
        self.false_list.clone()
    }

    async fn query_one(&self, q: &Question) -> Result<Option<String>> {
        for title in go_candidate_titles(&q.title) {
            if let Some(ans) = self.query_once(&title).await {
                if !ans.is_empty() {
                    return Ok(Some(ans));
                }
            }
        }
        Ok(None)
    }
}

// ============================================================================
// 3. TikuLike (LIKE知识库)
// ============================================================================

const LIKE_QUERY_API: &str = "https://app.datam.site/api/v1/query";
const LIKE_BALANCE_API: &str = "https://app.datam.site/api/v1/balance";

pub struct LikeProvider {
    client: reqwest::Client,
    tokens: Vec<String>,
    model: Option<String>,
    search: Value,
    vision: Value,
    retry: bool,
    retry_times: i64,
    balances: Mutex<HashMap<String, i64>>,
    count: AtomicUsize,
    balance_initialized: AtomicBool,
    balance_init_lock: Mutex<()>,
    disabled: bool,
    true_list: Vec<String>,
    false_list: Vec<String>,
}

fn load_like_tokens(conf: &BTreeMap<String, String>) -> Vec<String> {
    let Some(raw) = conf.get("tokens") else {
        return Vec::new();
    };
    if raw.is_empty() {
        return Vec::new();
    }
    if raw.contains(',') {
        raw.split(',')
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
            .map(|s| s.to_string())
            .collect()
    } else {
        let t = raw.trim();
        if t.is_empty() {
            Vec::new()
        } else {
            vec![t.to_string()]
        }
    }
}

fn like_question_text(kind: &str, title: &str, options: &str) -> String {
    let prefix = match kind {
        "single" => "【单选题】",
        "multiple" => "【多选题】",
        "completion" => "【填空题】",
        "judgement" => "【判断题】",
        _ => "【其他类型题目】",
    };
    let mut q = format!("{prefix}{title}\n");
    if kind == "single" || kind == "multiple" {
        q.push_str(&format!("选项为: {options}\n"));
    }
    q
}

fn join_valid_string_items(arr: &[Value]) -> Option<String> {
    let valid: Vec<String> = arr
        .iter()
        .filter(|v| !v.is_null() && !py_str(v).trim().is_empty())
        .map(|v| py_str(v))
        .collect();
    if valid.is_empty() {
        None
    } else {
        Some(valid.join("\n"))
    }
}

fn extract_like_answer_by_type(q_type: &str, answer: &Map<String, Value>) -> Option<String> {
    match q_type {
        "CHOICE" => answer
            .get("selectedOptions")
            .and_then(|v| v.as_array())
            .and_then(|arr| join_valid_string_items(arr)),
        "FILL_IN_BLANK" => answer
            .get("blanks")
            .and_then(|v| v.as_array())
            .and_then(|arr| join_valid_string_items(arr)),
        "JUDGMENT" => answer.get("isCorrect").filter(|v| !v.is_null()).map(|v| {
            if value_truthy(v) {
                "正确".to_string()
            } else {
                "错误".to_string()
            }
        }),
        _ => answer.get("otherText").filter(|v| !v.is_null()).map(py_str),
    }
}

fn parse_like_response(body: &str) -> Option<String> {
    let root: Value = serde_json::from_str(body).ok()?;
    let obj = root.as_object()?;
    if let Some(msg) = obj.get("message").filter(|v| value_truthy(v)) {
        log::info!("LIKE知识库响应消息: {}", py_str(msg));
    }
    let results = obj.get("results")?.as_object()?;
    if results.is_empty() {
        return None;
    }
    let output = results.get("output")?.as_object()?;
    let q_type_val = output.get("questionType").filter(|v| !v.is_null())?;
    let q_type = match q_type_val {
        Value::String(s) => s.as_str(),
        other => {
            return extract_like_answer_by_type(&py_str(other), output.get("answer")?.as_object()?)
        }
    };
    let answer = output.get("answer")?.as_object()?;
    extract_like_answer_by_type(q_type, answer)
}

impl LikeProvider {
    pub fn new(conf: &BTreeMap<String, String>) -> Result<Self> {
        let tokens = load_like_tokens(conf);
        let disabled = tokens.is_empty();

        // Python truthiness on ini strings: non-empty strings (including "false") are truthy;
        // missing keys use Python's bool defaults (False for search, True for vision/retry).
        let search = match conf.get("likeapi_search") {
            Some(s) => Value::String(s.clone()),
            None => Value::Bool(false),
        };
        let vision = match conf.get("likeapi_vision") {
            Some(s) => Value::String(s.clone()),
            None => Value::Bool(true),
        };
        let retry = match conf.get("likeapi_retry") {
            Some(s) => !s.is_empty(),
            None => true,
        };
        let retry_times = conf
            .get("likeapi_retry_times")
            .and_then(|s| s.trim().parse::<i64>().ok())
            .unwrap_or(3);
        let model = conf.get("likeapi_model").filter(|s| !s.is_empty()).cloned();

        Ok(Self {
            client: build_http_client(Some(Duration::from_secs(300)), true, ""),
            tokens,
            model,
            search,
            vision,
            retry,
            retry_times,
            balances: Mutex::new(HashMap::new()),
            count: AtomicUsize::new(0),
            balance_initialized: AtomicBool::new(false),
            balance_init_lock: Mutex::new(()),
            disabled,
            true_list: conf_true_list(conf),
            false_list: conf_false_list(conf),
        })
    }

    async fn get_api_balance(&self, token: &str) -> i64 {
        if token.is_empty() {
            return 0;
        }
        let res = self
            .client
            .get(LIKE_BALANCE_API)
            .header("Content-Type", "application/json")
            .header("Authorization", format!("Bearer {token}"))
            .send()
            .await;
        match res {
            Ok(r) if r.status().as_u16() == 200 => match r.text().await {
                Ok(t) => serde_json::from_str::<Value>(&t)
                    .ok()
                    .and_then(|v| v.get("balance").and_then(json_to_i64))
                    .unwrap_or(0),
                Err(_) => 0,
            },
            Ok(r) => {
                log::error!(
                    "{}请求余额接口失败，状态码: {}",
                    self.name(),
                    r.status().as_u16()
                );
                0
            }
            Err(e) => {
                log::error!("{}获取余额异常: {e}", self.name());
                0
            }
        }
    }

    async fn update_times(&self) {
        if self.tokens.is_empty() {
            log::warn!("{}未加载任何Token, 无法更新余额", self.name());
            return;
        }
        let mut balances = self.balances.lock().await;
        for token in &self.tokens {
            let balance = self.get_api_balance(token).await;
            balances.insert(token.clone(), balance);
            log::info!(
                "当前LIKE知识库Token: ...{} 的剩余查询次数为: {balance} (仅供参考, 实际次数以查询结果为准)",
                last_chars(token, 5)
            );
        }
    }

    async fn ensure_initial_balances(&self) {
        if self.balance_initialized.load(Ordering::Relaxed) {
            return;
        }
        let _guard = self.balance_init_lock.lock().await;
        if !self.balance_initialized.load(Ordering::Relaxed) {
            self.update_times().await;
            self.balance_initialized.store(true, Ordering::Relaxed);
        }
    }

    async fn query_single(&self, token: &str, query: &str) -> Option<String> {
        if token.is_empty() || query.is_empty() {
            return None;
        }
        let body = json!({
            "query": query,
            "model": self.model.as_deref().unwrap_or(""),
            "search": self.search.clone(),
            "vision": self.vision.clone(),
        });
        let res = self
            .client
            .post(LIKE_QUERY_API)
            .header("Content-Type", "application/json")
            .header("Authorization", format!("Bearer {token}"))
            .json(&body)
            .send()
            .await;
        match res {
            Ok(r) if r.status().as_u16() == 200 => match r.text().await {
                Ok(text) => parse_like_response(&text),
                Err(e) => {
                    log::error!("{}响应读取失败: {e}", self.name());
                    None
                }
            },
            Ok(r) => {
                log::error!("{}查询失败: 状态码 {}", self.name(), r.status().as_u16());
                None
            }
            Err(e) => {
                log::error!("{}查询异常: {e}", self.name());
                None
            }
        }
    }

    async fn query_inner(&self, q: &Question) -> Option<String> {
        self.ensure_initial_balances().await;
        let question = like_question_text(&q.kind, &q.title, &q.options);

        // Token selection: create/drop ThreadRng entirely within non-await statements.
        let initial = self.tokens.choose(&mut rand::thread_rng()).cloned();
        let Some(initial) = initial else {
            return None;
        };
        let token = {
            let balances = self.balances.lock().await;
            if balances.get(&initial).copied().unwrap_or(0) > 0 {
                Some(initial)
            } else {
                let available: Vec<String> = self
                    .tokens
                    .iter()
                    .filter(|t| balances.get(*t).copied().unwrap_or(0) > 0)
                    .cloned()
                    .collect();
                if available.is_empty() {
                    None
                } else {
                    available.choose(&mut rand::thread_rng()).cloned()
                }
            }
        };

        let token = match token {
            Some(t) => t,
            None => {
                log::error!("{}所有Token查询次数都不足", self.name());
                return None;
            }
        };

        let mut ans: Option<String> = None;
        let mut try_times: i64 = 0;
        while ans.as_ref().map(|s| s.is_empty()).unwrap_or(true)
            && self.retry
            && try_times < self.retry_times
        {
            ans = self.query_single(&token, &question).await;
            try_times += 1;
            if ans.as_ref().map(|s| !s.is_empty()).unwrap_or(false) {
                let mut balances = self.balances.lock().await;
                let entry = balances.entry(token.clone()).or_insert(0);
                *entry -= 1;
                log::info!(
                    "使用Token ...{} 查询成功，剩余次数: {}",
                    last_chars(&token, 5),
                    entry
                );
                break;
            }
        }

        // Refresh balances every 10th query (regardless of success/failure).
        let next_count = (self.count.fetch_add(1, Ordering::Relaxed) + 1) % 10;
        if next_count == 0 {
            self.update_times().await;
        }

        ans
    }
}

#[async_trait]
impl Provider for LikeProvider {
    fn name(&self) -> &str {
        "LIKE知识库"
    }

    fn is_disabled(&self) -> bool {
        self.disabled
    }

    fn true_list(&self) -> Vec<String> {
        self.true_list.clone()
    }

    fn false_list(&self) -> Vec<String> {
        self.false_list.clone()
    }

    async fn query_one(&self, q: &Question) -> Result<Option<String>> {
        if self.disabled {
            return Ok(None);
        }
        Ok(self.query_inner(q).await)
    }
}

// ============================================================================
// 4. TikuAdapter (开源题库适配器)
// ============================================================================

static ADAPTER_OPT_PREFIX_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[A-Za-z]\.?、?\s?").unwrap());

pub struct AdapterProvider {
    client: reqwest::Client,
    api: String,
    disabled: bool,
    true_list: Vec<String>,
    false_list: Vec<String>,
}

fn adapter_question_type(kind: &str) -> i32 {
    match kind {
        "single" => 0,
        "multiple" => 1,
        "completion" => 2,
        "judgement" => 3,
        _ => 4,
    }
}

fn adapter_options(raw: &str) -> Vec<String> {
    raw.split('\n')
        .map(|opt| ADAPTER_OPT_PREFIX_RE.replace(opt, "").into_owned())
        .collect()
}

fn parse_adapter_response(status: u16, body: &str) -> Option<String> {
    if status != 200 {
        return None;
    }
    let root: Value = serde_json::from_str(body).ok()?;
    let arr = root.get("answer")?.get("bestAnswer")?.as_array()?;
    if arr.is_empty() {
        return None;
    }
    let strings: Vec<&str> = arr.iter().map(|v| v.as_str()).collect::<Option<Vec<_>>>()?;
    Some(strings.join("\n").trim().to_string())
}

impl AdapterProvider {
    pub fn new(conf: &BTreeMap<String, String>) -> Result<Self> {
        let api = conf.get("url").cloned().unwrap_or_default();
        let disabled = api.trim().is_empty();
        Ok(Self {
            // Python sends no timeout for tikuAdapter.
            client: build_http_client(None, true, ""),
            api,
            disabled,
            true_list: conf_true_list(conf),
            false_list: conf_false_list(conf),
        })
    }
}

#[async_trait]
impl Provider for AdapterProvider {
    fn name(&self) -> &str {
        "TikuAdapter题库"
    }

    fn is_disabled(&self) -> bool {
        self.disabled
    }

    fn true_list(&self) -> Vec<String> {
        self.true_list.clone()
    }

    fn false_list(&self) -> Vec<String> {
        self.false_list.clone()
    }

    async fn query_one(&self, q: &Question) -> Result<Option<String>> {
        if self.disabled {
            return Ok(None);
        }
        let body = json!({
            "question": q.title.as_str(),
            "options": adapter_options(&q.options),
            "type": adapter_question_type(&q.kind),
        });
        let res = self.client.post(&self.api).json(&body).send().await;
        match res {
            Ok(r) => {
                let status = r.status().as_u16();
                if status != 200 {
                    return Ok(None);
                }
                let text = match r.text().await {
                    Ok(t) => t,
                    Err(e) => {
                        log::error!("{}响应读取异常: {e}", self.name());
                        return Ok(None);
                    }
                };
                Ok(parse_adapter_response(status, &text))
            }
            Err(e) => {
                log::error!("{}请求异常: {e}", self.name());
                Ok(None)
            }
        }
    }
}

// ============================================================================
// 5. AI (OpenAI 兼容大模型)
// ============================================================================

const AI_SYSTEM_SINGLE: &str = r#"本题为单选题，你只能选择一个选项，请根据题目和选项回答问题，以json格式输出正确的选项内容，示例回答：{"Answer": ["答案"]}。除此之外不要输出任何多余的内容，也不要使用MD语法。如果你使用了互联网搜索，也请不要返回搜索的结果和参考资料"#;
const AI_SYSTEM_MULTIPLE: &str = r#"本题为多选题，你必须选择两个或以上选项，请根据题目和选项回答问题，以json格式输出正确的选项内容，示例回答：{"Answer": ["答案1",
"答案2",
"答案3"]}。除此之外不要输出任何多余的内容，也不要使用MD语法。如果你使用了互联网搜索，也请不要返回搜索的结果和参考资料"#;
const AI_SYSTEM_COMPLETION: &str = r#"本题为填空题，你必须根据语境和相关知识填入合适的内容，请根据题目回答问题，以json格式输出正确的答案，示例回答：{"Answer": ["答案"]}。除此之外不要输出任何多余的内容，也不要使用MD语法。如果你使用了互联网搜索，也请不要返回搜索的结果和参考资料"#;
const AI_SYSTEM_JUDGEMENT: &str = r#"本题为判断题，你只能回答正确或者错误，请根据题目回答问题，以json格式输出正确的答案，示例回答：{"Answer": ["正确"]}。除此之外不要输出任何多余的内容，也不要使用MD语法。如果你使用了互联网搜索，也请不要返回搜索的结果和参考资料"#;
const AI_SYSTEM_DEFAULT: &str = r#"本题为简答题，你必须根据语境和相关知识填入合适的内容，请根据题目回答问题，以json格式输出正确的答案，示例回答：{"Answer": ["这是我的答案"]}。除此之外不要输出任何多余的内容，也不要使用MD语法。如果你使用了互联网搜索，也请不要返回搜索的结果和参考资料"#;

static MD_JSON_WRAPPER_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?s)^\s*```(?:json)?\s*(.*?)\s*```\s*$").unwrap());
static AI_OPTION_PREFIX_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[A-Z]\s*").unwrap());

/// Build `{endpoint}/chat/completions`, tolerating trailing slashes and endpoints
/// that already include the full path.
pub fn chat_completions_url(endpoint: &str) -> String {
    let base = endpoint.trim().trim_end_matches('/');
    if base.ends_with("/chat/completions") {
        base.to_string()
    } else {
        format!("{base}/chat/completions")
    }
}

fn remove_md_json_wrapper(md: &str) -> String {
    if let Some(caps) = MD_JSON_WRAPPER_RE.captures(md) {
        caps.get(1)
            .map(|m| m.as_str().trim().to_string())
            .unwrap_or_default()
    } else {
        md.trim().to_string()
    }
}

/// Shared OpenAI-style `{"Answer": [...]}` parser (used by both AI and SiliconFlow).
fn parse_openai_answer_json(text: &str) -> Option<String> {
    let cleaned = remove_md_json_wrapper(text);
    let val: Value = serde_json::from_str(&cleaned).ok()?;
    let arr = val.get("Answer")?.as_array()?;
    let items: Vec<&str> = arr.iter().map(|v| v.as_str()).collect::<Option<Vec<_>>>()?;
    Some(items.join("\n").trim().to_string())
}

fn message_answer_text(message: &Value) -> String {
    let content = message
        .get("content")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    if !content.trim().is_empty() {
        return content.to_string();
    }
    match message.get("reasoning_content") {
        Some(Value::String(s)) => s.clone(),
        _ => String::new(),
    }
}

fn parse_ai_completion_body(body: &str) -> Option<String> {
    let root: Value = serde_json::from_str(body).ok()?;
    let choices = root.get("choices")?.as_array()?;
    let first = choices.first()?;
    let msg = first.get("message")?;
    let text = message_answer_text(msg);
    match parse_openai_answer_json(&text) {
        Some(ans) => Some(ans),
        None => {
            log::error!("无法解析大模型输出内容; 待解析文本长度 {} 字符", text.len());
            None
        }
    }
}

fn clean_ai_options(raw: &str) -> String {
    raw.split('\n')
        .map(|line| AI_OPTION_PREFIX_RE.replace(line, "").into_owned())
        .collect::<Vec<_>>()
        .join("\n")
}

fn ai_system_prompt(kind: &str) -> &'static str {
    match kind {
        "single" => AI_SYSTEM_SINGLE,
        "multiple" => AI_SYSTEM_MULTIPLE,
        "completion" => AI_SYSTEM_COMPLETION,
        "judgement" => AI_SYSTEM_JUDGEMENT,
        _ => AI_SYSTEM_DEFAULT,
    }
}

fn ai_prompt_pair(kind: &str, title: &str, options: &str) -> (&'static str, String) {
    let system = ai_system_prompt(kind);
    let user = match kind {
        "single" | "multiple" => format!("题目：{title}\n选项：{}", clean_ai_options(options)),
        _ => format!("题目：{title}"),
    };
    (system, user)
}

fn make_ai_messages(system_content: &str, user_content: &str, feedback_text: &str) -> Vec<Value> {
    let mut messages = vec![json!({
        "role": "system",
        "content": system_content,
    })];
    if !feedback_text.is_empty() {
        messages.push(json!({
            "role": "system",
            "content": feedback_text,
        }));
    }
    messages.push(json!({
        "role": "user",
        "content": user_content,
    }));
    messages
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WorkFeedback {
    Text(String),
    Items(Vec<String>),
}

fn format_work_feedback(fb: &WorkFeedback) -> String {
    match fb {
        WorkFeedback::Text(s) => s.clone(),
        WorkFeedback::Items(items) => {
            if items.is_empty() {
                return String::new();
            }
            let mut lines = vec![FEEDBACK_GUIDE.to_string()];
            lines.extend(items.iter().cloned());
            lines.join("\n")
        }
    }
}

fn is_deepseek_v4_model(endpoint: &str, model: &str) -> bool {
    endpoint.to_lowercase().contains("api.deepseek.com")
        && model.to_lowercase().starts_with("deepseek-v4")
}

fn build_ai_chat_body(
    model: &str,
    endpoint: &str,
    messages: Vec<Value>,
    max_tokens: Option<i64>,
) -> Value {
    let mut body = Map::new();
    body.insert("model".to_string(), Value::String(model.to_string()));
    body.insert("messages".to_string(), Value::Array(messages));
    if let Some(mt) = max_tokens {
        body.insert("max_tokens".to_string(), Value::from(mt));
    }
    if is_deepseek_v4_model(endpoint, model) {
        body.insert("thinking".to_string(), json!({ "type": "disabled" }));
    }
    Value::Object(body)
}

pub struct AiProvider {
    client: reqwest::Client,
    endpoint: String,
    api_key: String,
    model: String,
    min_interval_seconds: i64,
    last_request_time: Mutex<Option<Instant>>,
    lock: Mutex<()>,
    work_feedback: RwLock<Option<WorkFeedback>>,
    disabled: bool,
    true_list: Vec<String>,
    false_list: Vec<String>,
}

impl AiProvider {
    pub fn new(conf: &BTreeMap<String, String>) -> Result<Self> {
        let endpoint = conf.get("endpoint").cloned().unwrap_or_default();
        let api_key = conf.get("key").cloned().unwrap_or_default();
        let model = conf.get("model").cloned().unwrap_or_default();
        let http_proxy = conf.get("http_proxy").cloned().unwrap_or_default();
        let min_interval_seconds = conf
            .get("min_interval_seconds")
            .and_then(|s| s.trim().parse::<i64>().ok())
            .unwrap_or(3);
        let disabled =
            endpoint.trim().is_empty() || api_key.trim().is_empty() || model.trim().is_empty();

        Ok(Self {
            client: build_http_client(Some(Duration::from_secs(600)), false, &http_proxy),
            endpoint,
            api_key,
            model,
            min_interval_seconds,
            last_request_time: Mutex::new(None),
            lock: Mutex::new(()),
            work_feedback: RwLock::new(None),
            disabled,
            true_list: conf_true_list(conf),
            false_list: conf_false_list(conf),
        })
    }

    /// Mirrors `AI.set_work_feedback` (string form).
    pub fn set_work_feedback(&self, feedback: &str) {
        if let Ok(mut w) = self.work_feedback.write() {
            *w = Some(WorkFeedback::Text(feedback.to_string()));
        }
    }

    /// Mirrors `AI.set_work_feedback` when given a list of feedback lines.
    pub fn set_work_feedback_items(&self, items: Vec<String>) {
        if let Ok(mut w) = self.work_feedback.write() {
            *w = if items.is_empty() {
                None
            } else {
                Some(WorkFeedback::Items(items))
            };
        }
    }

    pub fn clear_work_feedback(&self) {
        if let Ok(mut w) = self.work_feedback.write() {
            *w = None;
        }
    }

    pub fn build_work_feedback_text(&self) -> String {
        match self.work_feedback.read() {
            Ok(guard) => match guard.as_ref() {
                Some(fb) => format_work_feedback(fb),
                None => String::new(),
            },
            Err(_) => String::new(),
        }
    }

    async fn wait_for_interval(&self) {
        let last_guard = self.last_request_time.lock().await;
        if let Some(last) = *last_guard {
            let elapsed = last.elapsed().as_secs_f64();
            let min_iv = self.min_interval_seconds as f64;
            if elapsed < min_iv {
                let wait = secs_duration(min_iv - elapsed);
                drop(last_guard);
                log::debug!("API请求间隔过短, 等待 {} 秒", wait.as_secs_f64());
                tokio::time::sleep(wait).await;
            }
        }
    }

    async fn send_chat_request(&self, body: &Value) -> Option<reqwest::Response> {
        self.client
            .post(chat_completions_url(&self.endpoint))
            .header("Authorization", format!("Bearer {}", self.api_key))
            .header("Content-Type", "application/json")
            .json(body)
            .send()
            .await
            .map_err(|e| {
                log::error!("{}请求异常: {e}", self.name());
                e
            })
            .ok()
    }

    async fn query_locked(&self, q: &Question) -> Option<String> {
        let (system_prompt, user_content) = ai_prompt_pair(&q.kind, &q.title, &q.options);
        let feedback_text = self.build_work_feedback_text();
        let messages = make_ai_messages(&system_prompt, &user_content, &feedback_text);
        let body = build_ai_chat_body(&self.model, &self.endpoint, messages, None);

        self.wait_for_interval().await;
        *self.last_request_time.lock().await = Some(Instant::now());

        let resp = self.send_chat_request(&body).await?;
        let status = resp.status().as_u16();
        let text = match resp.text().await {
            Ok(t) => t,
            Err(e) => {
                log::error!("{}响应读取异常: {e}", self.name());
                return None;
            }
        };
        if status != 200 {
            log::error!(
                "{} API 返回非 200 状态码: {status} (响应长度 {})",
                self.name(),
                text.len()
            );
            return None;
        }
        parse_ai_completion_body(&text)
    }
}

#[async_trait]
impl Provider for AiProvider {
    fn name(&self) -> &str {
        "AI大模型答题"
    }

    fn is_disabled(&self) -> bool {
        self.disabled
    }

    fn true_list(&self) -> Vec<String> {
        self.true_list.clone()
    }

    fn false_list(&self) -> Vec<String> {
        self.false_list.clone()
    }

    async fn query_one(&self, q: &Question) -> Result<Option<String>> {
        if self.disabled {
            return Ok(None);
        }
        let _guard = self.lock.lock().await;
        Ok(self.query_locked(q).await)
    }

    async fn check_llm_connection(&self) -> Result<bool> {
        if self.disabled {
            return Ok(false);
        }
        let _guard = self.lock.lock().await;
        log::info!("正在检查 {} 连接...", self.name());
        let messages = vec![json!({
            "role": "user",
            "content": TEST_LLM_USER_PROMPT,
        })];
        let body = build_ai_chat_body(&self.model, &self.endpoint, messages, Some(200));

        self.wait_for_interval().await;
        *self.last_request_time.lock().await = Some(Instant::now());

        let Some(resp) = self.send_chat_request(&body).await else {
            return Ok(false);
        };
        if resp.status().as_u16() != 200 {
            log::error!(
                "{} 连接检查失败：HTTP {}",
                self.name(),
                resp.status().as_u16()
            );
            return Ok(false);
        }
        let Ok(text) = resp.text().await else {
            return Ok(false);
        };
        let ok = serde_json::from_str::<Value>(&text)
            .ok()
            .and_then(|v| v.get("choices").and_then(|c| c.as_array()).cloned())
            .and_then(|arr| arr.into_iter().next())
            .and_then(|c| c.get("message").cloned())
            .map(|m| !message_answer_text(&m).is_empty())
            .unwrap_or(false);
        if ok {
            log::info!("{} 连接检查成功", self.name());
        } else {
            log::error!("{} 连接检查失败：未收到响应", self.name());
        }
        Ok(ok)
    }
}

// ============================================================================
// 6. SiliconFlow (硅基流动大模型)
// ============================================================================

const SF_DEFAULT_ENDPOINT: &str = "https://api.siliconflow.cn/v1/chat/completions";
const SF_DEFAULT_MODEL: &str = "deepseek-ai/DeepSeek-V3";

const SF_SYSTEM_SINGLE: &str = r#"本题为单选题，请根据题目和选项选择唯一正确答案，输出的是选项的具体内容，而不是内容前的ABCD，并以JSON格式输出：示例回答：{"Answer": ["正确选项内容"]}。除此之外不要输出任何多余的内容，也不要使用MD语法。如果你使用了互联网搜索，也请不要返回搜索的结果和参考资料"#;
const SF_SYSTEM_MULTIPLE: &str = r#"本题为多选题，请选择所有正确选项，输出的是选项的具体内容，而不是内容前的ABCD，以JSON格式输出：示例回答：{"Answer": ["选项1","选项2"]}。除此之外不要输出任何多余的内容，也不要使用MD语法。如果你使用了互联网搜索，也请不要返回搜索的结果和参考资料"#;
const SF_SYSTEM_COMPLETION: &str = r#"本题为填空题，请直接给出填空内容，以JSON格式输出：示例回答：{"Answer": ["答案文本"]}。除此之外不要输出任何多余的内容，也不要使用MD语法。如果你使用了互联网搜索，也请不要返回搜索的结果和参考资料"#;
const SF_SYSTEM_JUDGEMENT: &str = r#"本题为判断题，请回答'正确'或'错误'，以JSON格式输出：示例回答：{"Answer": ["正确"]}。除此之外不要输出任何多余的内容，也不要使用MD语法。如果你使用了互联网搜索，也请不要返回搜索的结果和参考资料"#;

fn siliconflow_system_prompt(kind: &str) -> &'static str {
    match kind {
        "single" => SF_SYSTEM_SINGLE,
        "multiple" => SF_SYSTEM_MULTIPLE,
        "completion" => SF_SYSTEM_COMPLETION,
        "judgement" => SF_SYSTEM_JUDGEMENT,
        _ => "",
    }
}

fn siliconflow_query_payload(model: &str, kind: &str, title: &str, options: &str) -> Value {
    json!({
        "model": model,
        "messages": [
            { "role": "system", "content": siliconflow_system_prompt(kind) },
            { "role": "user", "content": format!("题目：{title}\n选项：{options}") },
        ],
        "stream": false,
        "max_tokens": 4096,
        "temperature": 0.7,
        "top_p": 0.7,
        "response_format": { "type": "text" },
    })
}

fn siliconflow_check_payload(model: &str) -> Value {
    json!({
        "model": model,
        "messages": [
            { "role": "user", "content": TEST_LLM_USER_PROMPT },
        ],
        "stream": false,
        "max_tokens": 10,
        "temperature": 0.7,
        "top_p": 0.7,
        "response_format": { "type": "text" },
    })
}

fn parse_siliconflow_answer_body(body: &str) -> Option<String> {
    let root: Value = serde_json::from_str(body).ok()?;
    let choices = root.get("choices")?.as_array()?;
    let content = choices.first()?.get("message")?.get("content")?.as_str()?;
    parse_openai_answer_json(content)
}

pub struct SiliconFlowProvider {
    client: reqwest::Client,
    api_endpoint: String,
    api_key: String,
    model_name: String,
    min_interval: i64,
    last_request_time: Mutex<Option<Instant>>,
    lock: Mutex<()>,
    disabled: bool,
    true_list: Vec<String>,
    false_list: Vec<String>,
}

impl SiliconFlowProvider {
    pub fn new(conf: &BTreeMap<String, String>) -> Result<Self> {
        let api_endpoint = conf
            .get("siliconflow_endpoint")
            .cloned()
            .unwrap_or_else(|| SF_DEFAULT_ENDPOINT.to_string());
        let api_key = conf.get("siliconflow_key").cloned().unwrap_or_default();
        let model_name = conf
            .get("siliconflow_model")
            .cloned()
            .unwrap_or_else(|| SF_DEFAULT_MODEL.to_string());
        let min_interval = conf
            .get("min_interval_seconds")
            .and_then(|s| s.trim().parse::<i64>().ok())
            .unwrap_or(3);
        let disabled = api_key.trim().is_empty() || api_endpoint.trim().is_empty();

        Ok(Self {
            client: build_http_client(Some(Duration::from_secs(30)), false, ""),
            api_endpoint,
            api_key,
            model_name,
            min_interval,
            last_request_time: Mutex::new(None),
            lock: Mutex::new(()),
            disabled,
            true_list: conf_true_list(conf),
            false_list: conf_false_list(conf),
        })
    }

    async fn wait_for_interval(&self) {
        let last_guard = self.last_request_time.lock().await;
        if let Some(last) = *last_guard {
            let elapsed = last.elapsed().as_secs_f64();
            let min_iv = self.min_interval as f64;
            if elapsed < min_iv {
                let wait = secs_duration(min_iv - elapsed);
                drop(last_guard);
                log::debug!("API请求间隔过短, 等待 {} 秒", wait.as_secs_f64());
                tokio::time::sleep(wait).await;
            }
        }
    }

    async fn post_payload(&self, payload: &Value) -> Option<reqwest::Response> {
        let res = self
            .client
            .post(&self.api_endpoint)
            .header("Authorization", format!("Bearer {}", self.api_key))
            .header("Content-Type", "application/json")
            .json(payload)
            .send()
            .await;
        match res {
            Ok(r) => {
                // Python updates last_request_time immediately after receiving an HTTP response.
                *self.last_request_time.lock().await = Some(Instant::now());
                Some(r)
            }
            Err(e) => {
                log::error!("硅基流动API异常：{e}");
                None
            }
        }
    }

    async fn query_locked(&self, q: &Question) -> Option<String> {
        let payload = siliconflow_query_payload(&self.model_name, &q.kind, &q.title, &q.options);
        self.wait_for_interval().await;
        let resp = self.post_payload(&payload).await?;
        let status = resp.status().as_u16();
        let text = resp.text().await.ok()?;
        if status != 200 {
            log::error!("API请求失败：{status} {text}");
            return None;
        }
        parse_siliconflow_answer_body(&text)
    }
}

#[async_trait]
impl Provider for SiliconFlowProvider {
    fn name(&self) -> &str {
        "硅基流动大模型"
    }

    fn is_disabled(&self) -> bool {
        self.disabled
    }

    fn true_list(&self) -> Vec<String> {
        self.true_list.clone()
    }

    fn false_list(&self) -> Vec<String> {
        self.false_list.clone()
    }

    async fn query_one(&self, q: &Question) -> Result<Option<String>> {
        if self.disabled {
            return Ok(None);
        }
        let _guard = self.lock.lock().await;
        Ok(self.query_locked(q).await)
    }

    async fn check_llm_connection(&self) -> Result<bool> {
        if self.disabled {
            return Ok(false);
        }
        let _guard = self.lock.lock().await;
        log::info!("正在检查 {} 连接...", self.name());
        let payload = siliconflow_check_payload(&self.model_name);
        self.wait_for_interval().await;
        let Some(resp) = self.post_payload(&payload).await else {
            return Ok(false);
        };
        let status = resp.status().as_u16();
        let text = match resp.text().await {
            Ok(t) => t,
            Err(_) => return Ok(false),
        };
        if status != 200 {
            log::error!("{} 连接检查失败：{status} {text}", self.name());
            return Ok(false);
        }
        let ok = serde_json::from_str::<Value>(&text)
            .ok()
            .and_then(|v| {
                let choices = v.get("choices")?.as_array()?;
                if choices.is_empty() {
                    return None;
                }
                choices[0].get("message")?.get("content").map(value_truthy)
            })
            .unwrap_or(false);
        if ok {
            log::info!("{} 连接检查成功", self.name());
        } else {
            log::error!("{} 连接检查失败：未收到有效响应", self.name());
        }
        Ok(ok)
    }
}

// ============================================================================
// 7. TikuManual (手动输入题库 - 非交互模式占位)
// ============================================================================

fn parse_manual_default_mode(raw: Option<&String>) -> String {
    let mode = raw
        .map(|s| s.trim().to_lowercase())
        .unwrap_or_else(|| "batch".to_string());
    if mode == "batch" || mode == "single" {
        mode
    } else {
        "batch".to_string()
    }
}

fn parse_manual_separator(raw: Option<&String>) -> String {
    let sep = raw.cloned().unwrap_or_else(|| ";".to_string());
    match sep.to_lowercase().as_str() {
        "\\n" | "newline" | "换行" => "\n".to_string(),
        "space" | "空格" => " ".to_string(),
        "tab" | "制表符" => "\t".to_string(),
        _ => sep,
    }
}

pub struct ManualProvider {
    pub default_mode: String,
    pub separator: String,
    true_list: Vec<String>,
    false_list: Vec<String>,
}

impl ManualProvider {
    pub fn new(conf: &BTreeMap<String, String>) -> Self {
        Self {
            default_mode: parse_manual_default_mode(conf.get("manual_mode_default")),
            separator: parse_manual_separator(conf.get("manual_mode_separator")),
            true_list: conf_true_list(conf),
            false_list: conf_false_list(conf),
        }
    }
}

#[async_trait]
impl Provider for ManualProvider {
    fn name(&self) -> &str {
        "手动输入题库"
    }

    fn is_disabled(&self) -> bool {
        false
    }

    fn is_manual(&self) -> bool {
        true
    }

    fn skip_answer_validation(&self) -> bool {
        true
    }

    fn true_list(&self) -> Vec<String> {
        self.true_list.clone()
    }

    fn false_list(&self) -> Vec<String> {
        self.false_list.clone()
    }

    async fn query_one(&self, _q: &Question) -> Result<Option<String>> {
        log::warn!("CLI manual input is not available in non-interactive mode (TikuManual); skipping question");
        Ok(None)
    }
}

// ============================================================================
// Factory
// ============================================================================

pub fn build_provider(name: &str, conf: &BTreeMap<String, String>) -> Result<Arc<dyn Provider>> {
    let provider: Arc<dyn Provider> = match name {
        "TikuYanxi" => Arc::new(YanxiProvider::new(conf)?),
        "TikuGo" => Arc::new(GoProvider::new(conf)?),
        "TikuLike" => Arc::new(LikeProvider::new(conf)?),
        "TikuAdapter" => Arc::new(AdapterProvider::new(conf)?),
        "AI" => Arc::new(AiProvider::new(conf)?),
        "SiliconFlow" => Arc::new(SiliconFlowProvider::new(conf)?),
        "TikuManual" => Arc::new(ManualProvider::new(conf)),
        other => return Err(anyhow!("未知的题库 provider: {other}")),
    };
    Ok(provider)
}

// ============================================================================
// Unit tests (pure local data only)
// ============================================================================

#[cfg(test)]
mod tests {
    use super::*;

    fn map_of(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }

    #[test]
    fn test_chat_completions_url_variants() {
        assert_eq!(
            chat_completions_url("https://api.deepseek.com"),
            "https://api.deepseek.com/chat/completions"
        );
        assert_eq!(
            chat_completions_url("https://api.deepseek.com/"),
            "https://api.deepseek.com/chat/completions"
        );
        assert_eq!(
            chat_completions_url("https://example.com/v1/"),
            "https://example.com/v1/chat/completions"
        );
        assert_eq!(
            chat_completions_url("https://example.com/v1/chat/completions"),
            "https://example.com/v1/chat/completions"
        );
        assert_eq!(
            chat_completions_url("https://example.com/v1/chat/completions/"),
            "https://example.com/v1/chat/completions"
        );
    }

    #[test]
    fn test_remove_md_json_wrapper_and_answer_parsing() {
        assert_eq!(
            parse_openai_answer_json("{\"Answer\": [\"A\"]}"),
            Some("A".to_string())
        );
        assert_eq!(
            parse_openai_answer_json("  ```json\n{\"Answer\": [\"答案1\", \"答案2\"]}\n```  "),
            Some("答案1\n答案2".to_string())
        );
        assert_eq!(
            parse_openai_answer_json("```\n{\"Answer\": [\"正确\"]}\n```"),
            Some("正确".to_string())
        );
        assert_eq!(
            parse_openai_answer_json("{\"Answer\": [\"  保留首尾 \\n\"]}"),
            Some("保留首尾".to_string())
        );
        // Non-string element -> Python join raises TypeError -> None
        assert_eq!(parse_openai_answer_json("{\"Answer\": [1, \"a\"]}"), None);
        assert_eq!(parse_openai_answer_json("{\"Answer\": \"abc\"}"), None);
        assert_eq!(parse_openai_answer_json("{\"answer\": [\"a\"]}"), None);
        assert_eq!(
            parse_openai_answer_json("前置说明 {\"Answer\": [\"a\"]}"),
            None
        );
        assert_eq!(parse_openai_answer_json("not json"), None);
    }

    #[test]
    fn test_message_answer_text_fallback() {
        assert_eq!(
            message_answer_text(
                &json!({"content": "  {\"Answer\":[\"对\"]}  ", "reasoning_content": "other"})
            ),
            "  {\"Answer\":[\"对\"]}  "
        );
        assert_eq!(
            message_answer_text(
                &json!({"content": "   ", "reasoning_content": "{\"Answer\":[\"对\"]}"})
            ),
            "{\"Answer\":[\"对\"]}"
        );
        assert_eq!(message_answer_text(&json!({"content": null})), "");

        let body = json!({
            "choices": [{"message": {"content": "", "reasoning_content": "```json\n{\"Answer\": [\"甲\"]}\n```"}}]
        })
        .to_string();
        assert_eq!(parse_ai_completion_body(&body), Some("甲".to_string()));
        assert_eq!(parse_ai_completion_body("{\"choices\": []}"), None);
    }

    #[test]
    fn test_ai_options_cleaning_and_prompts() {
        assert_eq!(
            clean_ai_options("A. 苹果\nB 香蕉\nC\t橙子\nD\na. 小写\nE. 句号"),
            ". 苹果\n香蕉\n橙子\n\na. 小写\n. 句号"
        );

        let (sys, user) = ai_prompt_pair("single", "1+1=?", "A. 1\nB. 2");
        assert_eq!(sys, AI_SYSTEM_SINGLE);
        assert_eq!(user, "题目：1+1=?\n选项：. 1\n. 2");

        let (sys, user) = ai_prompt_pair("multiple", "多选", "A x\nB y");
        assert_eq!(sys, "本题为多选题，你必须选择两个或以上选项，请根据题目和选项回答问题，以json格式输出正确的选项内容，示例回答：{\"Answer\": [\"答案1\",\n\"答案2\",\n\"答案3\"]}。除此之外不要输出任何多余的内容，也不要使用MD语法。如果你使用了互联网搜索，也请不要返回搜索的结果和参考资料");
        assert_eq!(user, "题目：多选\n选项：x\ny");

        for (kind, expected_sys) in [
            ("completion", AI_SYSTEM_COMPLETION),
            ("judgement", AI_SYSTEM_JUDGEMENT),
            ("shortanswer", AI_SYSTEM_DEFAULT),
            ("unknown", AI_SYSTEM_DEFAULT),
        ] {
            let (sys, user) = ai_prompt_pair(kind, "题干", "A. 选项不应出现");
            assert_eq!(sys, expected_sys);
            assert_eq!(user, "题目：题干");
        }
    }

    #[test]
    fn test_ai_messages_order_and_feedback() {
        let msgs = make_ai_messages("sys", "user", "");
        assert_eq!(msgs.len(), 2);
        assert_eq!(msgs[0]["role"], "system");
        assert_eq!(msgs[0]["content"], "sys");
        assert_eq!(msgs[1]["role"], "user");
        assert_eq!(msgs[1]["content"], "user");

        let msgs2 = make_ai_messages("sys", "user", "反馈内容");
        assert_eq!(msgs2.len(), 3);
        assert_eq!(msgs2[0], json!({"role": "system", "content": "sys"}));
        assert_eq!(msgs2[1], json!({"role": "system", "content": "反馈内容"}));
        assert_eq!(msgs2[2], json!({"role": "user", "content": "user"}));

        assert_eq!(format_work_feedback(&WorkFeedback::Text("".into())), "");
        assert_eq!(format_work_feedback(&WorkFeedback::Items(vec![])), "");
        assert_eq!(
            format_work_feedback(&WorkFeedback::Text("原文".into())),
            "原文"
        );
        assert_eq!(
            format_work_feedback(&WorkFeedback::Items(vec![
                "- 题目：A".into(),
                "- 题目：B".into()
            ])),
            format!("{FEEDBACK_GUIDE}\n- 题目：A\n- 题目：B")
        );

        let conf = map_of(&[
            ("endpoint", "https://example.com/v1"),
            ("key", "k"),
            ("model", "m"),
        ]);
        let p = AiProvider::new(&conf).unwrap();
        assert!(!p.is_disabled());
        assert_eq!(p.build_work_feedback_text(), "");
        p.set_work_feedback("上一轮错了");
        assert_eq!(p.build_work_feedback_text(), "上一轮错了");
        p.clear_work_feedback();
        assert_eq!(p.build_work_feedback_text(), "");
    }

    #[test]
    fn test_deepseek_v4_thinking_body() {
        assert!(is_deepseek_v4_model(
            "https://api.deepseek.com/v1",
            "deepseek-v4-flash"
        ));
        assert!(is_deepseek_v4_model(
            "HTTPS://API.DEEPSEEK.COM",
            "DeepSeek-V4-Pro"
        ));
        assert!(!is_deepseek_v4_model(
            "https://example.com/v1",
            "deepseek-v4-flash"
        ));
        assert!(!is_deepseek_v4_model(
            "https://api.deepseek.com/v1",
            "deepseek-chat"
        ));

        let body = build_ai_chat_body(
            "deepseek-v4-flash",
            "https://api.deepseek.com/v1",
            vec![],
            None,
        );
        assert_eq!(body.get("thinking"), Some(&json!({"type": "disabled"})));
        assert_eq!(body.get("max_tokens"), None);
        assert_eq!(body.get("temperature"), None);

        let check_body =
            build_ai_chat_body("deepseek-v4", "https://api.deepseek.com", vec![], Some(200));
        assert_eq!(check_body.get("max_tokens"), Some(&json!(200)));
    }

    #[test]
    fn test_parse_yanxi_response_rules() {
        let ok = parse_yanxi_response(
            200,
            r#"{"code": 1, "data": {"answer": "A", "times": 50}, "message": "ok"}"#,
        )
        .unwrap();
        assert_eq!(ok.code, 1);
        assert_eq!(ok.message, "ok");

        let str_code =
            parse_yanxi_response(200, r#"{"code": " 1 ", "data": {"answer": "B"}}"#).unwrap();
        assert_eq!(str_code.code, 1);

        let default_code = parse_yanxi_response(200, r#"{"data": null}"#).unwrap();
        assert_eq!(default_code.code, 0);
        assert!(default_code.data.is_none());

        let msg_num = parse_yanxi_response(200, r#"{"code": 0, "message": 123}"#).unwrap();
        assert_eq!(msg_num.message, "123");

        assert!(parse_yanxi_response(200, r#"{"code": true, "data": {}}"#).is_none());
        assert!(parse_yanxi_response(200, r#"{"code": "abc", "data": {}}"#).is_none());
        assert!(parse_yanxi_response(200, r#"{"code": 1.5, "data": {}}"#).is_none());
        assert!(parse_yanxi_response(200, r#"{"code": 1, "data": []}"#).is_none());
        assert!(parse_yanxi_response(200, "[]").is_none());
        assert!(parse_yanxi_response(200, "bad json").is_none());
        assert!(parse_yanxi_response(500, r#"{"code": 1}"#).is_none());
    }

    #[test]
    fn test_go_candidates_and_response() {
        assert_eq!(
            go_candidate_titles("【单选题】 1+1=?"),
            vec!["【单选题】 1+1=?".to_string(), "1+1=?".to_string()]
        );
        // Both regexes apply independently to the original title, then dedup preserves order.
        assert_eq!(
            go_candidate_titles("【单选】 [数学] 题干"),
            vec![
                "【单选】 [数学] 题干".to_string(),
                "[数学] 题干".to_string()
            ]
        );
        assert_eq!(
            go_candidate_titles("[数学] 题干"),
            vec!["[数学] 题干".to_string(), "题干".to_string()]
        );
        // Python keeps raw `title` as first candidate (only stripped variants 2 & 3 are filtered if empty).
        assert_eq!(go_candidate_titles("   "), vec!["   ".to_string()]);

        let p = parse_go_response(200, r#"{"code": "1", "data": " 答案A ", "msg": "ok"}"#).unwrap();
        assert_eq!(p.code, 1);
        assert_eq!(p.answer, "答案A");
        assert!(!p.is_throttled);

        let throttled =
            parse_go_response(200, r#"{"code": 0, "msg": "操作速度太快，请稍后再试"}"#).unwrap();
        assert_ne!(throttled.code, 1);
        assert!(throttled.is_throttled);

        let bad_code = parse_go_response(200, r#"{"code": "abc", "data": 123}"#).unwrap();
        assert_eq!(bad_code.code, 0);
        assert_eq!(bad_code.answer, "123");

        assert!(parse_go_response(429, "{}").is_none());
        assert!(parse_go_response(200, "not json").is_none());
    }

    #[test]
    fn test_go_config_validation() {
        let conf = map_of(&[
            ("go_min_interval", "-1"),
            ("go_retry_times", "0"),
            ("go_retry_backoff", "bad"),
        ]);
        let p = GoProvider::new(&conf).unwrap();
        assert_eq!(p.min_interval, 1.0);
        assert_eq!(p.retry_times, 3);
        assert_eq!(p.retry_backoff, 1.2);
        assert!(!p.is_disabled());
    }

    #[test]
    fn test_like_tokens_and_question_format() {
        assert_eq!(
            load_like_tokens(&map_of(&[("tokens", " a , , b ,c")])),
            vec!["a", "b", "c"]
        );
        assert_eq!(
            load_like_tokens(&map_of(&[("tokens", "  solo  ")])),
            vec!["solo"]
        );
        assert!(load_like_tokens(&map_of(&[("tokens", " , ")])).is_empty());
        assert!(load_like_tokens(&BTreeMap::new()).is_empty());

        assert_eq!(
            like_question_text("single", "题干", "A.甲, B.乙"),
            "【单选题】题干\n选项为: A.甲, B.乙\n"
        );
        assert_eq!(
            like_question_text("completion", "填空题干", "忽略"),
            "【填空题】填空题干\n"
        );
        assert_eq!(
            like_question_text("other", "其他", ""),
            "【其他类型题目】其他\n"
        );
    }

    #[test]
    fn test_like_response_extraction() {
        let choice = r#"{"message": "", "results": {"output": {"questionType": "CHOICE", "answer": {"selectedOptions": ["A", null, "  ", "B"]}}}}"#;
        assert_eq!(parse_like_response(choice), Some("A\nB".to_string()));

        let blank = r#"{"results": {"output": {"questionType": "FILL_IN_BLANK", "answer": {"blanks": ["空1", "空2"]}}}}"#;
        assert_eq!(parse_like_response(blank), Some("空1\n空2".to_string()));

        let judge_true = r#"{"results": {"output": {"questionType": "JUDGMENT", "answer": {"isCorrect": true}}}}"#;
        assert_eq!(parse_like_response(judge_true), Some("正确".to_string()));
        let judge_false = r#"{"results": {"output": {"questionType": "JUDGMENT", "answer": {"isCorrect": false}}}}"#;
        assert_eq!(parse_like_response(judge_false), Some("错误".to_string()));
        // Python truthiness: non-empty string "false" is truthy
        let judge_str = r#"{"results": {"output": {"questionType": "JUDGMENT", "answer": {"isCorrect": "false"}}}}"#;
        assert_eq!(parse_like_response(judge_str), Some("正确".to_string()));

        let other = r#"{"results": {"output": {"questionType": "ESSAY", "answer": {"otherText": "简答内容"}}}}"#;
        assert_eq!(parse_like_response(other), Some("简答内容".to_string()));

        assert_eq!(
            parse_like_response(
                r#"{"results": {"output": {"questionType": "CHOICE", "answer": {"selectedOptions": []}}}}"#
            ),
            None
        );
        assert_eq!(parse_like_response(r#"{"results": {}}"#), None);
        assert_eq!(parse_like_response(r#"{"message": "余额不足"}"#), None);
    }

    #[test]
    fn test_like_config_string_truthiness_and_disable() {
        // Python ini string 'false' is non-empty -> truthy -> retry enabled
        let conf = map_of(&[("tokens", "tok"), ("likeapi_retry", "false")]);
        let p = LikeProvider::new(&conf).unwrap();
        assert!(p.retry);
        assert_eq!(p.search, Value::Bool(false));
        assert_eq!(p.vision, Value::Bool(true));

        let conf2 = map_of(&[
            ("tokens", "tok"),
            ("likeapi_search", "false"),
            ("likeapi_vision", "true"),
        ]);
        let p2 = LikeProvider::new(&conf2).unwrap();
        assert_eq!(p2.search, json!("false"));
        assert_eq!(p2.vision, json!("true"));

        let disabled = LikeProvider::new(&BTreeMap::new()).unwrap();
        assert!(disabled.is_disabled());
    }

    #[test]
    fn test_adapter_options_types_and_response() {
        assert_eq!(adapter_question_type("single"), 0);
        assert_eq!(adapter_question_type("multiple"), 1);
        assert_eq!(adapter_question_type("completion"), 2);
        assert_eq!(adapter_question_type("judgement"), 3);
        assert_eq!(adapter_question_type("shortanswer"), 4);

        assert_eq!(
            adapter_options("A. 苹果\nB、梨\nC 香蕉\nD . 橙子\n"),
            vec!["苹果", "梨", "香蕉", ". 橙子", ""]
        );
        assert_eq!(adapter_options(""), vec![""]);

        assert_eq!(
            parse_adapter_response(
                200,
                r#"{"plat": 0, "answer": {"bestAnswer": [" A ", "B"]}}"#
            ),
            Some("A \nB".to_string())
        );
        assert_eq!(
            parse_adapter_response(200, r#"{"answer": {"bestAnswer": []}}"#),
            None
        );
        assert_eq!(parse_adapter_response(200, r#"{"answer": {}}"#), None);
        assert_eq!(parse_adapter_response(500, "{}"), None);
    }

    #[test]
    fn test_siliconflow_payloads_and_parsing() {
        let body = siliconflow_query_payload("m", "completion", "题干", "A. 保留前缀");
        assert_eq!(body["messages"][0]["role"], "system");
        assert_eq!(body["messages"][0]["content"], SF_SYSTEM_COMPLETION);
        assert_eq!(
            body["messages"][1]["content"],
            "题目：题干\n选项：A. 保留前缀"
        );
        assert_eq!(body["max_tokens"], 4096);
        assert_eq!(body["temperature"], 0.7);
        assert_eq!(body["top_p"], 0.7);
        assert_eq!(body["response_format"], json!({"type": "text"}));

        let other = siliconflow_query_payload("m", "shortanswer", "题干", "opts");
        assert_eq!(other["messages"][0]["content"], "");
        assert_eq!(other["messages"][1]["content"], "题目：题干\n选项：opts");

        assert_eq!(SF_SYSTEM_JUDGEMENT.contains("'正确'"), true);

        let check = siliconflow_check_payload("m");
        assert_eq!(check["messages"].as_array().unwrap().len(), 1);
        assert_eq!(check["max_tokens"], 10);
        assert_eq!(
            check["messages"][0]["content"],
            "你好，请回答：1+1 等于几？只回答数字。"
        );

        let resp =
            json!({"choices": [{"message": {"content": "```json\n{\"Answer\": [\"x\"]}\n```"}}]})
                .to_string();
        assert_eq!(parse_siliconflow_answer_body(&resp), Some("x".to_string()));
        // No reasoning_content fallback for SiliconFlow
        let no_content =
            json!({"choices": [{"message": {"reasoning_content": "{\"Answer\":[\"x\"]}"}}]})
                .to_string();
        assert_eq!(parse_siliconflow_answer_body(&no_content), None);
    }

    #[test]
    fn test_provider_init_disabled_rules_and_lists() {
        let mut conf = map_of(&[
            ("submit", "true"),
            ("cover_rate", "0.9"),
            ("true_list", "对, 正确 ,Yes"),
            ("false_list", "错, 错误"),
        ]);
        assert_eq!(conf_true_list(&conf), vec!["对", " 正确 ", "Yes"]);
        assert_eq!(conf_false_list(&conf), vec!["错", " 错误"]);

        // Yanxi disabled when tokens empty/missing
        assert!(YanxiProvider::new(&conf).unwrap().is_disabled());
        conf.insert("tokens".into(), "".into());
        assert!(YanxiProvider::new(&conf).unwrap().is_disabled());
        conf.insert("tokens".into(), "tok1,tok2".into());
        let y = YanxiProvider::new(&conf).unwrap();
        assert!(!y.is_disabled());
        assert_eq!(y.tokens, vec!["tok1", "tok2"]);
        assert_eq!(y.true_list(), vec!["对", " 正确 ", "Yes"]);

        // AI disabled when endpoint/key/model missing or empty
        assert!(AiProvider::new(&conf).unwrap().is_disabled());
        conf.insert("endpoint".into(), "https://example.com/v1".into());
        conf.insert("key".into(), "sk-test".into());
        assert!(AiProvider::new(&conf).unwrap().is_disabled());
        conf.insert("model".into(), "gpt".into());
        assert!(!AiProvider::new(&conf).unwrap().is_disabled());

        // SiliconFlow key required, default model differs from template default per spec
        let sf = SiliconFlowProvider::new(&conf).unwrap();
        assert!(sf.is_disabled());
        conf.insert("siliconflow_key".into(), "sk-sf".into());
        let sf2 = SiliconFlowProvider::new(&conf).unwrap();
        assert!(!sf2.is_disabled());
        assert_eq!(sf2.api_endpoint, SF_DEFAULT_ENDPOINT);
        assert_eq!(sf2.model_name, SF_DEFAULT_MODEL);

        // Adapter requires url
        assert!(AdapterProvider::new(&conf).unwrap().is_disabled());
        conf.insert("url".into(), "http://localhost:8080/query".into());
        assert!(!AdapterProvider::new(&conf).unwrap().is_disabled());

        // TikuGo never disabled
        assert!(!GoProvider::new(&conf).unwrap().is_disabled());
    }

    #[test]
    fn test_manual_and_factory() {
        let conf = map_of(&[
            ("manual_mode_default", " SINGLE "),
            ("manual_mode_separator", "换行"),
        ]);
        let m = ManualProvider::new(&conf);
        assert_eq!(m.default_mode, "single");
        assert_eq!(m.separator, "\n");
        assert!(m.is_manual());
        assert!(m.skip_answer_validation());
        assert!(!m.is_disabled());
        assert_eq!(m.name(), "手动输入题库");

        assert_eq!(parse_manual_default_mode(Some(&"invalid".into())), "batch");
        assert_eq!(parse_manual_separator(Some(&"\\n".into())), "\n");
        assert_eq!(parse_manual_separator(Some(&"space".into())), " ");
        assert_eq!(parse_manual_separator(Some(&"tab".into())), "\t");
        assert_eq!(parse_manual_separator(None), ";");

        for name in [
            "TikuYanxi",
            "TikuGo",
            "TikuLike",
            "TikuAdapter",
            "AI",
            "SiliconFlow",
            "TikuManual",
        ] {
            assert!(
                build_provider(name, &BTreeMap::new()).is_ok(),
                "should build {name}"
            );
        }
        assert!(build_provider("TikuFallback", &BTreeMap::new()).is_err());
        assert!(build_provider("Unknown", &BTreeMap::new()).is_err());
    }

    #[tokio::test]
    async fn test_manual_query_does_not_block() {
        let p = ManualProvider::new(&BTreeMap::new());
        let q = Question {
            id: "1".into(),
            title: "测试".into(),
            options: String::new(),
            kind: "single".into(),
            answer_field: Map::new(),
        };
        assert_eq!(p.query_one(&q).await.unwrap(), None);
    }

    #[test]
    fn test_last_chars() {
        assert_eq!(last_chars("abcdefgh", 5), "defgh");
        assert_eq!(last_chars("短", 5), "短");
    }
}
