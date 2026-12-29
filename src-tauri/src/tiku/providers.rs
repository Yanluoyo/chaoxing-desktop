use super::{default_false_list, default_true_list, Provider, Question};
use anyhow::{anyhow, Result};
use async_trait::async_trait;
use regex::Regex;
use serde_json::{json, Map, Value};
use std::collections::BTreeMap;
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


// ============================================================================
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

    fn set_work_feedback(&self, feedback: &str) {
        Self::set_work_feedback(self, feedback);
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
// Factory (OpenAI-compatible AI provider only)
// ============================================================================

pub fn build_provider(name: &str, conf: &BTreeMap<String, String>) -> Result<Arc<dyn Provider>> {
    match name {
        "AI" => Ok(Arc::new(AiProvider::new(conf)?)),
        other => Err(anyhow!("仅支持 OpenAI 兼容 AI 接口，未知或不支持的 provider: {other}")),
    }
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
    fn test_ai_provider_init_disabled_rules_and_feedback() {
        let conf = BTreeMap::new();
        assert!(AiProvider::new(&conf).unwrap().is_disabled());

        let conf = map_of(&[
            ("endpoint", "https://api.deepseek.com/v1/"),
            ("key", "sk-test"),
            ("model", "deepseek-chat"),
            ("true_list", "对,是"),
            ("false_list", "错,否"),
        ]);
        let p = AiProvider::new(&conf).unwrap();
        assert!(!p.is_disabled());
        assert_eq!(p.true_list(), vec!["对", "是"]);
        assert_eq!(p.false_list(), vec!["错", "否"]);
        assert_eq!(p.build_work_feedback_text(), "");

        p.set_work_feedback_items(vec!["题目A选错".into(), "题目B漏选".into()]);
        let text = p.build_work_feedback_text();
        assert!(text.contains(FEEDBACK_GUIDE));
        assert!(text.contains("题目A选错") && text.contains("题目B漏选"));

        p.clear_work_feedback();
        assert_eq!(p.build_work_feedback_text(), "");
    }

    #[test]
    fn test_factory_accepts_only_ai() {
        let conf = map_of(&[
            ("endpoint", "https://api.deepseek.com/v1"),
            ("key", "sk-test"),
            ("model", "deepseek-chat"),
        ]);
        assert!(build_provider("AI", &conf).is_ok());
        for bad in ["TikuYanxi", "TikuGo", "TikuLike", "TikuAdapter", "SiliconFlow", "TikuManual", "Unknown"] {
            assert!(build_provider(bad, &conf).is_err(), "{bad} should not be supported");
        }
    }
}
