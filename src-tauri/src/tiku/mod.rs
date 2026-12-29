pub mod providers;

use crate::answer_check::check_answer;
use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct Question {
    pub id: String,
    pub title: String,
    pub options: String,
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(rename = "answerField")]
    pub answer_field: serde_json::Map<String, Value>,
}

#[async_trait]
pub trait Provider: Send + Sync {
    fn name(&self) -> &str;
    fn is_disabled(&self) -> bool;
    fn is_manual(&self) -> bool {
        false
    }
    fn skip_answer_validation(&self) -> bool {
        false
    }
    fn true_list(&self) -> Vec<String> {
        default_true_list()
    }
    fn false_list(&self) -> Vec<String> {
        default_false_list()
    }
    async fn query_one(&self, q: &Question) -> anyhow::Result<Option<String>>;
    async fn check_llm_connection(&self) -> anyhow::Result<bool> {
        Ok(true)
    }
}

pub fn default_true_list() -> Vec<String> {
    ["正确", "对", "√", "是"]
        .into_iter()
        .map(|s| s.to_string())
        .collect()
}

pub fn default_false_list() -> Vec<String> {
    ["错误", "错", "×", "否", "不对", "不正确"]
        .into_iter()
        .map(|s| s.to_string())
        .collect()
}

pub fn judgement_select(answer: &str, true_list: &[String], false_list: &[String], disabled: bool) -> bool {
    if disabled {
        return false;
    }
    let a = answer.trim().to_lowercase();
    const TRUE_LIST: [&str; 9] = ["true", "t", "1", "对", "正确", "√", "是", "yes", "y"];
    const FALSE_LIST: [&str; 11] = ["false", "f", "0", "错", "错误", "×", "否", "no", "n", "不对", "不正确"];
    if TRUE_LIST.contains(&a.as_str()) {
        return true;
    }
    if FALSE_LIST.contains(&a.as_str()) {
        return false;
    }
    if true_list.iter().any(|x| x.to_lowercase() == a) {
        return true;
    }
    if false_list.iter().any(|x| x.to_lowercase() == a) {
        return false;
    }
    rand::random::<bool>()
}

pub struct CacheDao {
    path: PathBuf,
    lock: Mutex<()>,
}

impl CacheDao {
    pub fn new(path: PathBuf) -> Self {
        Self {
            path,
            lock: Mutex::new(()),
        }
    }

    fn read_map(&self) -> serde_json::Map<String, Value> {
        if let Ok(text) = std::fs::read_to_string(&self.path) {
            if let Ok(v) = serde_json::from_str::<Value>(&text) {
                if let Some(obj) = v.as_object() {
                    return obj.clone();
                }
            }
            if let (Some(i), Some(j)) = (text.find('{'), text.rfind('}')) {
                if let Ok(v) = serde_json::from_str::<Value>(&text[i..=j]) {
                    if let Some(obj) = v.as_object() {
                        return obj.clone();
                    }
                }
            }
        }
        serde_json::Map::new()
    }

    fn write_map(&self, map: &serde_json::Map<String, Value>) {
        if let Some(parent) = self.path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        if let Ok(text) = serde_json::to_string_pretty(&Value::Object(map.clone())) {
            let tmp = self.path.with_extension("json.tmp");
            if std::fs::write(&tmp, text).is_ok() {
                let _ = std::fs::rename(&tmp, &self.path);
            }
        }
    }

    pub fn get(&self, key: &str) -> Option<String> {
        let _g = self.lock.lock().ok()?;
        self.read_map()
            .get(key)
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .map(|s| s.to_string())
    }

    pub fn add(&self, key: &str, value: &str) {
        if let Ok(_g) = self.lock.lock() {
            let mut map = self.read_map();
            map.insert(key.to_string(), Value::String(value.to_string()));
            self.write_map(&map);
        }
    }
}

fn clean_title(title: &str) -> String {
    static RE_NUM: std::sync::LazyLock<regex::Regex> =
        std::sync::LazyLock::new(|| regex::Regex::new(r"^\d+").unwrap());
    static RE_SCORE: std::sync::LazyLock<regex::Regex> =
        std::sync::LazyLock::new(|| regex::Regex::new(r"（\d+\.\d+分）$").unwrap());
    let t = RE_NUM.replace(title, "");
    RE_SCORE.replace(&t, "").into_owned()
}

pub struct TikuManager {
    pub disabled: bool,
    pub submit: bool,
    pub cover_rate: f64,
    pub true_list: Vec<String>,
    pub false_list: Vec<String>,
    pub is_manual: bool,
    pub skip_answer_validation: bool,
    pub providers: Vec<Arc<dyn Provider>>,
    pub cache: CacheDao,
    pub feedback: tokio::sync::RwLock<Option<String>>,
    pub conf: BTreeMap<String, String>,
}

impl TikuManager {
    /// Mirrors `Tiku.get_tiku_from_config` + `init_tiku`.
    pub fn from_config(conf: &BTreeMap<String, String>, cache_path: PathBuf) -> Self {
        let provider_str = conf.get("provider").cloned().unwrap_or_default();
        let names: Vec<String> = provider_str
            .split(',')
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();

        const VALID: [&str; 7] = [
            "TikuYanxi",
            "TikuGo",
            "TikuLike",
            "TikuAdapter",
            "AI",
            "SiliconFlow",
            "TikuManual",
        ];

        let mut providers: Vec<Arc<dyn Provider>> = Vec::new();
        let mut disabled = false;
        if names.is_empty() || names.iter().any(|n| !VALID.contains(&n.as_str())) {
            disabled = true;
        } else {
            for n in &names {
                match providers::build_provider(n, conf) {
                    Ok(p) => providers.push(p),
                    Err(e) => {
                        log::error!("初始化题库 {n} 失败: {e}");
                        disabled = true;
                    }
                }
            }
        }
        if providers.iter().all(|p| p.is_disabled()) {
            disabled = true;
        }

        let submit = conf.get("submit").map(|s| s == "true").unwrap_or(false);
        let cover_rate = conf
            .get("cover_rate")
            .and_then(|s| s.parse::<f64>().ok())
            .unwrap_or(0.8);
        let true_list = conf
            .get("true_list")
            .map(|s| s.split(',').map(|x| x.to_string()).collect())
            .unwrap_or_else(default_true_list);
        let false_list = conf
            .get("false_list")
            .map(|s| s.split(',').map(|x| x.to_string()).collect())
            .unwrap_or_else(default_false_list);
        let is_manual = providers.iter().any(|p| p.is_manual());
        let skip_validation = providers.len() > 1;

        Self {
            disabled,
            submit,
            cover_rate,
            true_list,
            false_list,
            is_manual,
            skip_answer_validation: skip_validation,
            providers,
            cache: CacheDao::new(cache_path),
            feedback: tokio::sync::RwLock::new(None),
            conf: conf.clone(),
        }
    }

    pub fn get_submit_params(&self) -> &'static str {
        if self.submit {
            ""
        } else {
            "1"
        }
    }

    pub fn judgement_select(&self, answer: &str) -> bool {
        judgement_select(answer, &self.true_list, &self.false_list, self.disabled)
    }

    pub async fn set_work_feedback(&self, feedback: &str) {
        *self.feedback.write().await = if feedback.is_empty() {
            None
        } else {
            Some(feedback.to_string())
        };
    }

    pub async fn check_llm_connection(&self) -> bool {
        if self.disabled {
            return true;
        }
        for p in &self.providers {
            match p.check_llm_connection().await {
                Ok(true) => continue,
                _ => return false,
            }
        }
        true
    }

    async fn query_single_provider_all(
        &self,
        p: &Arc<dyn Provider>,
        q_list: &[Question],
        query_delay: f64,
        skip_cache: bool,
    ) -> Vec<Option<String>> {
        let mut results: Vec<Option<String>> = vec![None; q_list.len()];
        let mut pending: Vec<usize> = Vec::new();
        let mut cleaned: Vec<Question> = q_list.to_vec();
        for (i, q) in cleaned.iter_mut().enumerate() {
            q.title = clean_title(&q.title);
            if !skip_cache {
                if let Some(ans) = self.cache.get(&q.title) {
                    results[i] = Some(ans.trim().to_string());
                    continue;
                }
            }
            pending.push(i);
        }
        if pending.is_empty() {
            return results;
        }
        let sub_q: Vec<Question> = pending.iter().map(|&i| cleaned[i].clone()).collect();
        let mut sub_res = Vec::with_capacity(sub_q.len());
        for q in &sub_q {
            if query_delay > 0.0 {
                tokio::time::sleep(Duration::from_secs_f64(query_delay)).await;
            }
            let r = match p.query_one(q).await {
                Ok(Some(ans)) if !ans.is_empty() => {
                    let a = ans.trim().to_string();
                    if check_answer(
                        &a,
                        &q.kind,
                        &p.true_list(),
                        &p.false_list(),
                        p.is_manual() || p.skip_answer_validation(),
                    ) {
                        Some(a)
                    } else {
                        None
                    }
                }
                _ => None,
            };
            sub_res.push(r);
        }
        for (k, &idx) in pending.iter().enumerate() {
            if let Some(ans) = sub_res[k].take() {
                self.cache.add(&cleaned[idx].title, &ans);
                results[idx] = Some(ans);
            }
        }
        results
    }

    pub async fn query_all(&self, q_list: &[Question], query_delay: f64) -> Vec<Option<String>> {
        if self.disabled {
            return vec![None; q_list.len()];
        }
        let skip_cache = self.feedback.read().await.is_some();
        if self.providers.len() <= 1 {
            if let Some(p) = self.providers.first() {
                if p.is_disabled() {
                    return vec![None; q_list.len()];
                }
                return self
                    .query_single_provider_all(p, q_list, query_delay, skip_cache)
                    .await;
            }
            return vec![None; q_list.len()];
        }

        // Multi-provider fallback chain (TikuFallback._query_all)
        let mut results: Vec<Option<String>> = vec![None; q_list.len()];
        let mut pending_indices: Vec<usize> = Vec::new();
        let mut cleaned: Vec<Question> = q_list.to_vec();
        for (i, q) in cleaned.iter_mut().enumerate() {
            q.title = clean_title(&q.title);
            if !skip_cache {
                if let Some(ans) = self.cache.get(&q.title) {
                    results[i] = Some(ans.trim().to_string());
                    continue;
                }
            }
            pending_indices.push(i);
        }

        for p in &self.providers {
            if pending_indices.is_empty() {
                break;
            }
            if p.is_disabled() {
                continue;
            }
            let sub_q: Vec<Question> =
                pending_indices.iter().map(|&i| cleaned[i].clone()).collect();
            // Each provider goes through its own query_all (cache + validation + write)
            let sub_answers = self
                .query_single_provider_all(p, &sub_q, query_delay, skip_cache)
                .await;
            if sub_answers.len() != pending_indices.len() {
                continue;
            }
            let mut next_pending = Vec::new();
            for (k, &orig_idx) in pending_indices.iter().enumerate() {
                match &sub_answers[k] {
                    Some(ans) if !ans.is_empty() => results[orig_idx] = Some(ans.clone()),
                    _ => next_pending.push(orig_idx),
                }
            }
            pending_indices = next_pending;
        }

        // Outer validation pass (skip_validation=true for fallback chain, still caches)
        for item in results.iter_mut().flatten() {
            let trimmed = item.trim().to_string();
            *item = trimmed;
        }
        results
    }
}
