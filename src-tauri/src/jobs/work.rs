use crate::answer_check::{
    best_option_by_similarity, clean_res, clean_res_str, cut, is_subsequence, normalize_answer_text,
};
use crate::client::Chaoxing;
use crate::font::FontDecoder;
use crate::models::{py_str, value_to_string, value_truthy, Course, Job, JobInfo, StudyResult};
use crate::tiku::{Question, TikuManager};
use rand::seq::SliceRandom;
use regex::Regex;
use scraper::{ElementRef, Html, Selector};
use serde_json::{Map, Value};
use std::sync::LazyLock;
use std::time::Duration;
use tokio_util::sync::CancellationToken;

const WORK_URL: &str = "https://mooc1.chaoxing.com/mooc-ans/api/work";
const SUBMIT_URL: &str = "https://mooc1.chaoxing.com/mooc-ans/work/addStudentWorkNew";
const RECORD_LIST_URL: &str = "https://mooc1.chaoxing.com/mooc-ans/work/record-list";
const RECORD_DETAIL_URL: &str = "https://mooc1.chaoxing.com/mooc-ans/work/record-detail";

// Content-Type is set automatically by `post_form` for urlencoded form bodies.
const SUBMIT_HEADERS: [(&str, &str); 12] = [
    ("Host", "mooc1.chaoxing.com"),
    ("sec-ch-ua-platform", "\"Windows\""),
    ("X-Requested-With", "XMLHttpRequest"),
    (
        "User-Agent",
        "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/129.0.0.0 Safari/537.36 Edg/129.0.0.0",
    ),
    ("Accept", "application/json, text/javascript, */*; q=0.01"),
    (
        "sec-ch-ua",
        "\"Microsoft Edge\";v=\"129\", \"Not=A?Brand\";v=\"8\", \"Chromium\";v=\"129\"",
    ),
    ("sec-ch-ua-mobile", "?0"),
    ("Origin", "https://mooc1.chaoxing.com"),
    ("Sec-Fetch-Site", "same-origin"),
    ("Sec-Fetch-Mode", "cors"),
    ("Sec-Fetch-Dest", "empty"),
    (
        "Accept-Language",
        "zh-CN,zh;q=0.9,en;q=0.8,en-GB;q=0.7,en-US;q=0.6,ja;q=0.5",
    ),
];

pub struct DecodedWork {
    pub form_fields: Vec<(String, String)>,
    pub questions: Vec<Question>,
}

#[derive(Debug, Clone)]
pub struct FormAnswerItem {
    pub id: String,
    pub answer: String,
    pub type_code: String,
    pub is_cover: bool,
}

struct WorkResultInfo {
    all_correct: bool,
    feedback: Vec<String>,
    score: f64,
    #[allow(dead_code)]
    times: i64,
    unknown: usize,
}

enum FetchOutcome {
    Success(DecodedWork),
    SkipNotCreated,
    Forbidden,
    Failed(String),
}

/// Returns true if the sleep completed without cancellation.
async fn sleep_interruptible(cancel: &CancellationToken, secs: f64) -> bool {
    if cancel.is_cancelled() {
        return false;
    }
    if secs <= 0.0 {
        return true;
    }
    tokio::select! {
        _ = cancel.cancelled() => false,
        _ = tokio::time::sleep(Duration::from_secs_f64(secs)) => true,
    }
}

fn set_form_field(fields: &mut Vec<(String, String)>, key: &str, value: &str) {
    if let Some(entry) = fields.iter_mut().find(|(k, _)| k == key) {
        entry.1 = value.to_string();
    } else {
        fields.push((key.to_string(), value.to_string()));
    }
}

fn get_form_field<'a>(fields: &'a [(String, String)], key: &str) -> Option<&'a str> {
    fields
        .iter()
        .find(|(k, _)| k == key)
        .map(|(_, v)| v.as_str())
}

fn question_type_name(type_code: &str) -> &'static str {
    match type_code {
        "0" => "single",
        "1" => "multiple",
        "2" => "completion",
        "3" => "judgement",
        "4" => "shortanswer",
        _ => "unknown",
    }
}

/// Equivalent of `decode_questions_info` in `api/decode.py` using `scraper` + `FontDecoder`.
pub fn decode_questions_info(html: &str) -> anyhow::Result<DecodedWork> {
    let doc = Html::parse_document(html);

    let form_sel = Selector::parse("form").unwrap();
    let form = doc
        .select(&form_sel)
        .next()
        .ok_or_else(|| anyhow::anyhow!("未找到章节检测表单 <form>"))?;

    // 1. Hidden inputs: skip missing/empty name or name containing lowercase "answer".
    let input_sel = Selector::parse("input").unwrap();
    let mut form_fields: Vec<(String, String)> = Vec::new();
    for input in form.select(&input_sel) {
        let name = match input.value().attr("name") {
            Some(n) => n,
            None => continue,
        };
        if name.is_empty() || name.contains("answer") {
            continue;
        }
        let value = input.value().attr("value").unwrap_or("");
        set_form_field(&mut form_fields, name, value);
    }

    // 2. Font encryption detection (`<style id="cxSecretStyle">` anywhere in document).
    let style_sel = Selector::parse("style").unwrap();
    let has_font_encryption = doc
        .select(&style_sel)
        .any(|s| s.value().attr("id") == Some("cxSecretStyle"));
    let font_decoder = if has_font_encryption {
        match FontDecoder::from_html(html) {
            Ok(decoder) => Some(decoder),
            Err(e) => {
                log::warn!("初始化字体解码器失败，忽略字体解码: {e}");
                None
            }
        }
    } else {
        log::warn!("未找到字体文件，可能是未加密的题目不进行解密");
        None
    };

    // 3. Extract questions inside first <form>.
    let q_sel = Selector::parse("div.singleQuesId").unwrap();
    let tmu_sel = Selector::parse("div.TiMu").unwrap();
    let title_sel = Selector::parse("div.Zy_TItle").unwrap();
    let ul_sel = Selector::parse("ul").unwrap();
    let li_sel = Selector::parse("li").unwrap();

    let mut questions: Vec<Question> = Vec::new();
    for div_tag in form.select(&q_sel) {
        let question_id = div_tag.value().attr("data").unwrap_or("").to_string();
        let q_type_code = div_tag
            .select(&tmu_sel)
            .next()
            .and_then(|e| e.value().attr("data"))
            .unwrap_or("")
            .to_string();
        if q_type_code.parse::<u32>().ok().filter(|n| *n <= 4).is_none() {
            log::info!("未知题型代码 -> {q_type_code}");
        }
        let q_type = question_type_name(&q_type_code).to_string();

        // Title: text nodes + <img src="..."> placeholders in document order.
        let q_title = match div_tag.select(&title_sel).next() {
            Some(title_div) => {
                let mut raw = String::new();
                append_title_descendants(title_div, &mut raw);
                let cleaned = raw.replace(['\r', '\t', '\n'], "");
                match font_decoder.as_ref() {
                    Some(dec) => dec.decode(&cleaned),
                    None => cleaned,
                }
            }
            None => String::new(),
        };

        // Options: first <ul>, all descendant <li>.
        let mut q_options: Vec<String> = Vec::new();
        if let Some(ul) = div_tag.select(&ul_sel).next() {
            for li in ul.select(&li_sel) {
                q_options.push(extract_choice(&li, font_decoder.as_ref()));
            }
        }
        // Rust UTF-8 lexicographic string order equals Unicode code point order.
        q_options.sort();
        let options_str = q_options.join("\n");

        let mut answer_field: Map<String, Value> = Map::new();
        answer_field.insert(format!("answer{question_id}"), Value::String(String::new()));
        answer_field.insert(
            format!("answertype{question_id}"),
            Value::String(q_type_code),
        );

        questions.push(Question {
            id: question_id,
            title: q_title,
            options: options_str,
            kind: q_type,
            answer_field,
        });
    }

    let joined_ids = questions
        .iter()
        .map(|q| q.id.as_str())
        .collect::<Vec<_>>()
        .join(",");
    set_form_field(&mut form_fields, "answerwqbid", &format!("{joined_ids},"));

    Ok(DecodedWork {
        form_fields,
        questions,
    })
}

fn append_title_descendants(el: ElementRef<'_>, out: &mut String) {
    for node in el.descendants() {
        let val = node.value();
        if let Some(text) = val.as_text() {
            out.push_str(text);
        } else if let Some(elem) = val.as_element() {
            if elem.name() == "img" {
                let src = elem.attr("src").unwrap_or("");
                out.push_str(&format!("<img src=\"{src}\">"));
            }
        }
    }
}

fn extract_choice(li: &ElementRef<'_>, font_decoder: Option<&FontDecoder>) -> String {
    let aria = li.value().attr("aria-label").filter(|s| !s.is_empty());
    let choice = match aria {
        Some(a) => a.to_string(),
        None => li.text().collect::<String>(),
    };
    if choice.is_empty() {
        return String::new();
    }
    let mut cleaned = choice.replace(['\r', '\t', '\n'], "");
    if let Some(dec) = font_decoder {
        cleaned = dec.decode(&cleaned);
    }
    let mut cleaned = cleaned.trim().to_string();
    if cleaned.ends_with("选择") {
        let cut_len = cleaned.len() - "选择".len();
        cleaned = cleaned[..cut_len].trim_end().to_string();
    }
    cleaned
}

/// Formats a non-empty tiku answer string into Chaoxing's answer format (without random fallback).
fn convert_res_to_answer(
    q_type: &str,
    res: &str,
    options: &str,
    judgement_true: bool,
) -> String {
    match q_type {
        "multiple" => {
            let options_list = cut(Some(options));
            let res_list = cut(Some(res));
            let mut answer = String::new();
            if let (Some(opts), Some(rl)) = (options_list, res_list) {
                for a in clean_res(&rl) {
                    let mut matched = false;
                    for o in &opts {
                        if is_subsequence(&a, o) {
                            if let Some(ch) = o.chars().next() {
                                answer.push(ch);
                            }
                            matched = true;
                            break;
                        }
                    }
                    if !matched {
                        let best = best_option_by_similarity(&a, &opts, 0.8);
                        answer.push_str(&best);
                    }
                }
                let mut chars: Vec<char> = answer.chars().collect();
                chars.sort();
                chars.dedup();
                answer = chars.into_iter().collect();
            }
            answer
        }
        "single" => {
            let mut answer = String::new();
            if let Some(opts) = cut(Some(options)) {
                let t_res = clean_res_str(res);
                if let Some(first) = t_res.first() {
                    for o in &opts {
                        if is_subsequence(first, o) {
                            answer = o.chars().next().map(|c| c.to_string()).unwrap_or_default();
                            break;
                        }
                    }
                    if answer.is_empty() {
                        answer = best_option_by_similarity(first, &opts, 0.8);
                    }
                }
            }
            answer
        }
        "judgement" => {
            if judgement_true {
                "true".to_string()
            } else {
                "false".to_string()
            }
        }
        _ => res.to_string(),
    }
}

pub fn random_answer(options: &str, q_type: &str) -> String {
    if options.is_empty() {
        return String::new();
    }

    match q_type {
        "multiple" => {
            let op_list = match cut(Some(options)) {
                Some(list) if !list.is_empty() => list,
                _ => {
                    log::error!("选项为空, 未能正确提取题目选项信息! 请反馈并提供以上信息");
                    return String::new();
                }
            };
            let n = op_list.len();
            let select_count = if n <= 1 {
                n
            } else {
                let max_possible = n.min(4);
                let min_possible = n.min(2);
                let all_weights: &[f64] = match max_possible {
                    2 => &[1.0],
                    3 => &[0.3, 0.7],
                    4 => &[0.1, 0.5, 0.4],
                    5 => &[0.1, 0.4, 0.3, 0.2],
                    _ => &[0.3, 0.4, 0.3],
                };
                let possible_count = max_possible - min_possible + 1;
                let weights = &all_weights[..possible_count.min(all_weights.len())];
                let weights_sum: f64 = weights.iter().sum();
                if weights_sum > 0.0 {
                    let mut r = rand::random::<f64>() * weights_sum;
                    let mut chosen_idx = weights.len() - 1;
                    for (i, w) in weights.iter().enumerate() {
                        r -= *w;
                        if r <= 0.0 {
                            chosen_idx = i;
                            break;
                        }
                    }
                    min_possible + chosen_idx
                } else {
                    min_possible + (rand::random::<usize>() % weights.len().max(1))
                }
            };

            let mut rng = rand::thread_rng();
            let selected: Vec<&String> = op_list.choose_multiple(&mut rng, select_count).collect();
            let mut chars: Vec<char> = selected
                .iter()
                .filter_map(|opt| opt.chars().next())
                .collect();
            chars.sort();
            chars.into_iter().collect()
        }
        "single" => {
            let lines: Vec<&str> = options.split('\n').collect();
            let mut rng = rand::thread_rng();
            lines
                .choose(&mut rng)
                .and_then(|line| line.chars().next())
                .map(|c| c.to_string())
                .unwrap_or_default()
        }
        "judgement" => {
            if rand::random::<bool>() {
                "true".to_string()
            } else {
                "false".to_string()
            }
        }
        _ => String::new(),
    }
}

fn decide_py_flag(
    submit_param: &str,
    is_manual_mode: bool,
    cover_rate_pct: f64,
    cover_threshold_rate: f64,
    rollback_times: usize,
) -> &'static str {
    if submit_param == "1" {
        "1"
    } else if is_manual_mode
        || cover_rate_pct >= cover_threshold_rate * 100.0
        || rollback_times >= 1
    {
        ""
    } else {
        "1"
    }
}

/// Assemble the final top-level POST fields (`questions` dict in Python after deleting `"questions"`).
pub fn build_submit_form(
    base_fields: &[(String, String)],
    items: &[FormAnswerItem],
    py_flag: &str,
) -> Vec<(String, String)> {
    let mut form = base_fields.to_vec();
    set_form_field(&mut form, "pyFlag", py_flag);
    for item in items {
        let answer_val = if py_flag == "1" && !item.is_cover {
            ""
        } else {
            item.answer.as_str()
        };
        set_form_field(&mut form, &format!("answer{}", item.id), answer_val);
        set_form_field(
            &mut form,
            &format!("answertype{}", item.id),
            &item.type_code,
        );
    }
    form
}

fn work_page_query(course: &Course, job: &Job, job_info: &JobInfo) -> Vec<(String, String)> {
    vec![
        ("api".into(), "1".into()),
        ("workId".into(), job.jobid.replace("work-", "")),
        ("jobid".into(), job.jobid.clone()),
        ("originJobId".into(), job.jobid.clone()),
        ("needRedirect".into(), "true".into()),
        ("skipHeader".into(), "true".into()),
        ("knowledgeid".into(), job_info.get_str("knowledgeid")),
        ("ktoken".into(), job_info.get_str("ktoken")),
        ("cpi".into(), job_info.get_str("cpi")),
        ("ut".into(), "s".into()),
        ("clazzId".into(), course.clazz_id.clone()),
        ("type".into(), String::new()),
        ("enc".into(), job.enc.clone()),
        ("mooc2".into(), "1".into()),
        ("courseid".into(), course.course_id.clone()),
    ]
}

async fn fetch_work_questions(
    cx: &Chaoxing,
    course: &Course,
    job: &Job,
    job_info: &JobInfo,
    cancel: &CancellationToken,
) -> FetchOutcome {
    let url = WORK_URL;
    let query = work_page_query(course, job, job_info);
    let mut last_err = String::from("unknown fetch error");

    for attempt in 0..3 {
        if cancel.is_cancelled() {
            return FetchOutcome::Failed("cancelled".into());
        }
        match cx.get(url, &query, &[], 20).await {
            Ok(resp) => {
                // PermissionError-equivalent skip: quiz not created by teacher.
                if resp.text.contains("教师未创建完成该测验") {
                    return FetchOutcome::SkipNotCreated;
                }
                if resp.status == 403 {
                    return FetchOutcome::Forbidden;
                }
                match decode_questions_info(&resp.text) {
                    Ok(decoded)
                        if resp.status == 200 && !decoded.questions.is_empty() =>
                    {
                        return FetchOutcome::Success(decoded);
                    }
                    Ok(_) => {
                        last_err = format!("请求返回无效数据 (Code: {})", resp.status);
                    }
                    Err(e) => {
                        last_err = format!("解析章节检测题目失败: {e}");
                    }
                }
            }
            Err(e) => {
                last_err = format!("{e}");
            }
        }

        log::warn!("无效响应，重试中 ({}/3): {}", attempt + 1, last_err);
        if attempt < 2 && !sleep_interruptible(cancel, 1.0).await {
            return FetchOutcome::Failed("cancelled".into());
        }
    }

    FetchOutcome::Failed(last_err)
}

pub async fn study_work(
    cx: &Chaoxing,
    tiku: &TikuManager,
    query_delay: f64,
    work_max_retries: usize,
    work_redo_enabled: bool,
    course: &Course,
    job: &Job,
    job_info: &JobInfo,
    cancel: &CancellationToken,
) -> StudyResult {
    if tiku.disabled {
        return StudyResult::Success;
    }

    let max_retries: usize = if work_redo_enabled {
        work_max_retries.max(1)
    } else {
        0
    };

    // Keep retry/rollback state local to this invocation (no process-global sticky state).
    let mut rollback_times: usize = 0;
    let mut feedback_history: Vec<String> = Vec::new();
    let mut last_submitted_score = 0.0f64;

    for attempt in 0..=max_retries {
        if cancel.is_cancelled() {
            return StudyResult::Success;
        }
        if attempt > 0 {
            log::warn!(
                "章节检测重做第 {}/{} 轮，携带上一轮错误反馈重新作答",
                attempt,
                max_retries
            );
            if !sleep_interruptible(cancel, 2.0).await {
                return StudyResult::Success;
            }
        }

        // 1. Fetch and parse questions (up to 3 fetch attempts internally).
        let DecodedWork {
            form_fields,
            mut questions,
        } = match fetch_work_questions(cx, course, job, job_info, cancel).await {
            FetchOutcome::Success(decoded) => decoded,
            FetchOutcome::SkipNotCreated => {
                log::warn!("跳过章节检测: 教师未创建完成该测验");
                return StudyResult::Success;
            }
            FetchOutcome::Forbidden => {
                log::warn!("获取章节检测题目遇到权限错误 (HTTP 403)");
                return StudyResult::Forbidden;
            }
            FetchOutcome::Failed(err) => {
                if attempt > 0 {
                    log::error!(
                        "重做轮无法获取题目(上一轮提交成绩 {} 分), 该课程可能仅允许作答一次: {}",
                        last_submitted_score,
                        err
                    );
                } else {
                    log::error!("获取章节检测题目失败, 达到最大重试次数: {err}");
                }
                return StudyResult::Error;
            }
        };

        // 2. Provide previous round wrong-answer feedback to tiku before querying.
        if !feedback_history.is_empty() {
            tiku.set_work_feedback(&feedback_history.join("\n")).await;
        }

        // 3. Query tiku and convert/format answers per question.
        let total_questions = questions.len();
        let mut answers = tiku.query_all(&questions, query_delay).await;
        if answers.len() != total_questions {
            answers.resize_with(total_questions, || None);
        }

        let mut found_answers: usize = 0;
        let mut form_items: Vec<FormAnswerItem> = Vec::with_capacity(total_questions);

        for (q, res) in questions.iter_mut().zip(answers.iter()) {
            log::debug!("当前题目信息 -> {:?}", q);
            let (answer, is_cover) = match res {
                Some(res_str) if !res_str.is_empty() => {
                    let judgement_true = if q.kind == "judgement" {
                        tiku.judgement_select(res_str)
                    } else {
                        false
                    };
                    let formatted =
                        convert_res_to_answer(&q.kind, res_str, &q.options, judgement_true);
                    if formatted.is_empty() {
                        log::warn!("找到答案但答案未能匹配 -> {}\t随机选择答案", res_str);
                        (random_answer(&q.options, &q.kind), false)
                    } else {
                        found_answers += 1;
                        (formatted, true)
                    }
                }
                _ => (random_answer(&q.options, &q.kind), false),
            };

            let type_key = format!("answertype{}", q.id);
            let answer_key = format!("answer{}", q.id);
            let type_code = q
                .answer_field
                .get(&type_key)
                .map(value_to_string)
                .unwrap_or_default();
            q.answer_field
                .insert(answer_key, Value::String(answer.clone()));

            log::info!("{} 填写答案为 {}", q.title, answer);
            form_items.push(FormAnswerItem {
                id: q.id.clone(),
                answer,
                type_code,
                is_cover,
            });
        }

        let cover_rate = (found_answers as f64 / total_questions as f64) * 100.0;
        log::info!("章节检测题库覆盖率： {:.0}%", cover_rate);

        let is_manual_mode = tiku.is_manual || tiku.providers.iter().any(|p| p.is_manual());
        let py_flag = decide_py_flag(
            tiku.get_submit_params(),
            is_manual_mode,
            cover_rate,
            tiku.cover_rate,
            rollback_times,
        );
        if py_flag == "1" && tiku.get_submit_params() != "1" {
            log::info!("章节检测题库覆盖率低于{:.0}%，不予提交", tiku.cover_rate * 100.0);
        }

        let form_body = build_submit_form(&form_fields, &form_items, py_flag);

        // 4. Submit via addStudentWorkNew.
        let res = match cx
            .post_form(SUBMIT_URL, &[], &form_body, &SUBMIT_HEADERS, 20)
            .await
        {
            Ok(r) => r,
            Err(e) => {
                log::error!("{}答题请求异常 -> {e}", if py_flag == "" { "提交" } else { "保存" });
                return StudyResult::Error;
            }
        };

        if res.status != 200 {
            log::error!(
                "{}答题失败 -> {}",
                if py_flag == "" { "提交" } else { "保存" },
                res.text
            );
            return StudyResult::Error;
        }

        let action_label = if py_flag == "" { "提交" } else { "保存" };
        match res.json() {
            Ok(res_json) => {
                let status_ok = res_json.get("status").map(value_truthy).unwrap_or(false);
                let msg = res_json
                    .get("msg")
                    .map(value_to_string)
                    .unwrap_or_default();
                if status_ok {
                    log::info!("{action_label}答题成功 -> {msg}");
                } else {
                    log::error!("{action_label}答题失败 -> {msg}");
                    return StudyResult::Error;
                }
            }
            Err(e) => {
                log::error!("{action_label}答题响应解析失败 -> {e}");
                return StudyResult::Error;
            }
        }

        // 5. Save-only mode cannot check grade; keep original behavior and return Success.
        if py_flag == "1" {
            return StudyResult::Success;
        }

        // 6. Check submitted grade and decide whether to redo.
        let result_info = check_work_result(cx, course, job, job_info, &form_body, cancel).await;
        let result_info = match result_info {
            Some(info) => info,
            None => {
                if cancel.is_cancelled() {
                    return StudyResult::Success;
                }
                log::info!("无法获取成绩详情，按原行为返回成功");
                return StudyResult::Success;
            }
        };

        let score = result_info.score;
        let unknown = result_info.unknown;
        if result_info.all_correct {
            log::info!("章节检测全部正确（成绩 {} 分），通过！", score);
            return StudyResult::Success;
        }
        if score >= 99.95 {
            if unknown > 0 {
                log::warn!(
                    "成绩 {} 分达到满分, 以分数为准通过（{} 题答案字段未能解析, 建议人工复核）",
                    score,
                    unknown
                );
            } else {
                log::info!("逐题比对存在格式差异, 但成绩 {} 分达到满分, 以分数为准, 通过！", score);
            }
            return StudyResult::Success;
        }
        if unknown > 0 {
            log::warn!(
                "{} 题答案字段解析失败且成绩 {} 分未达满分, 跳过重做判定",
                unknown,
                score
            );
            return StudyResult::Success;
        }

        // 7. Wrong answers exist; collect feedback and possibly redo.
        let feedback = result_info.feedback;
        let wrong_count = feedback.len();
        if attempt >= max_retries {
            log::warn!(
                "章节检测有 {}/{} 题回答错误（成绩 {} 分），已保留本次成绩, 请人工检查处理",
                wrong_count,
                total_questions,
                score
            );
            return StudyResult::Success;
        }

        log::warn!(
            "章节检测有 {}/{} 题回答错误（成绩 {} 分），已将错误反馈给AI，准备重新作答提交 (第 {}/{} 轮)",
            wrong_count,
            total_questions,
            score,
            attempt + 1,
            max_retries + 1
        );
        rollback_times += 1;
        last_submitted_score = score;
        feedback_history = feedback;
    }

    log::error!("章节检测重试 {} 次仍未全部正确，请人工检查处理", max_retries + 1);
    StudyResult::Error
}

async fn check_work_result(
    cx: &Chaoxing,
    course: &Course,
    job: &Job,
    job_info: &JobInfo,
    submitted_form: &[(String, String)],
    cancel: &CancellationToken,
) -> Option<WorkResultInfo> {
    let default_work_id = job.jobid.replace("work-", "");
    let work_id = get_form_field(submitted_form, "workId")
        .filter(|s| !s.is_empty())
        .or_else(|| get_form_field(submitted_form, "workRelationId").filter(|s| !s.is_empty()))
        .unwrap_or(&default_work_id)
        .to_string();
    let work_answer_id = get_form_field(submitted_form, "workAnswerId")
        .filter(|s| !s.is_empty())
        .unwrap_or("")
        .to_string();
    let course_id = course.course_id.clone();
    let class_id = course.clazz_id.clone();
    let cpi = if !course.cpi.is_empty() {
        course.cpi.clone()
    } else {
        get_form_field(submitted_form, "cpi")
            .unwrap_or("")
            .to_string()
    };

    // Step 1: poll record-list up to 5 times.
    let mut records: Vec<(i64, f64)> = Vec::new();
    let list_query = vec![
        ("courseId".to_string(), course_id.clone()),
        ("classId".to_string(), class_id.clone()),
        ("workId".to_string(), work_id.clone()),
        ("workAnswerId".to_string(), work_answer_id.clone()),
        ("cpi".to_string(), cpi.clone()),
        ("api".to_string(), "1".to_string()),
        ("mooc2".to_string(), "1".to_string()),
        ("ut".to_string(), "s".to_string()),
    ];

    for attempt in 0..5 {
        if cancel.is_cancelled() {
            return None;
        }
        match cx.get(RECORD_LIST_URL, &list_query, &[], 20).await {
            Ok(resp) => {
                let parsed = parse_work_record_list(&resp.text);
                if !parsed.is_empty() {
                    records = parsed;
                    break;
                }
            }
            Err(e) => {
                log::warn!("获取章节检测作答记录失败 (第{}次): {}", attempt + 1, e);
            }
        }
        if attempt < 4 && !sleep_interruptible(cancel, 1.5).await {
            return None;
        }
    }

    if records.is_empty() {
        // Fallback: revisit work page and infer status.
        log::warn!("无法获取章节检测作答记录，尝试通过题目页状态判断");
        let knowledgeid = if value_truthy(&job_info.knowledgeid) {
            py_str(&job_info.knowledgeid)
        } else {
            String::new()
        };
        let ktoken = if value_truthy(&job_info.ktoken) {
            py_str(&job_info.ktoken)
        } else {
            String::new()
        };
        let fallback_cpi = if value_truthy(&job_info.cpi) {
            py_str(&job_info.cpi)
        } else {
            cpi.clone()
        };
        let query = vec![
            ("api".to_string(), "1".to_string()),
            ("workId".to_string(), job.jobid.replace("work-", "")),
            ("jobid".to_string(), job.jobid.clone()),
            ("originJobId".to_string(), job.jobid.clone()),
            ("needRedirect".to_string(), "true".to_string()),
            ("skipHeader".to_string(), "true".to_string()),
            ("knowledgeid".to_string(), knowledgeid),
            ("ktoken".to_string(), ktoken),
            ("cpi".to_string(), fallback_cpi),
            ("ut".to_string(), "s".to_string()),
            ("clazzId".to_string(), class_id.clone()),
            ("type".to_string(), String::new()),
            ("enc".to_string(), job.enc.clone()),
            ("mooc2".to_string(), "1".to_string()),
            ("courseid".to_string(), course_id.clone()),
        ];

        let html = match cx.get(WORK_URL, &query, &[], 20).await {
            Ok(resp) => resp.text,
            Err(e) => {
                log::warn!("兜底判断章节检测状态失败: {e}");
                return None;
            }
        };

        if html.contains("answerwqbid") {
            log::warn!("题目页仍可编辑, 推断章节检测未全部正确(未核对成绩)");
            return Some(WorkResultInfo {
                all_correct: false,
                feedback: Vec::new(),
                score: 0.0,
                times: 0,
                unknown: 0,
            });
        } else if html.contains("正确答案") && html.contains("我的答案") {
            let detail = parse_work_record_detail(&html);
            if !detail.is_empty() {
                let (all_correct, feedback, unknown) = compare_detail_questions(&detail);
                let score = extract_inline_score(&html);
                return Some(WorkResultInfo {
                    all_correct,
                    feedback,
                    score,
                    times: 0,
                    unknown,
                });
            }
        }
        return None;
    }

    let latest_times = records.iter().map(|r| r.0).max().unwrap_or(0);
    // Python `dict(records)` keeps the last value for duplicate keys.
    let latest_score = records
        .iter()
        .filter(|r| r.0 == latest_times)
        .map(|r| r.1)
        .last()
        .unwrap_or(0.0);

    let detail_query = vec![
        ("courseId".to_string(), course_id),
        ("classId".to_string(), class_id),
        ("workId".to_string(), work_id),
        ("workAnswerId".to_string(), work_answer_id),
        ("times".to_string(), latest_times.to_string()),
        ("cpi".to_string(), cpi),
        ("ut".to_string(), "s".to_string()),
        ("isdisplaytable".to_string(), "0".to_string()),
        ("firstHeader".to_string(), "2".to_string()),
        ("isWork".to_string(), "false".to_string()),
        ("workSystem".to_string(), "0".to_string()),
        ("api".to_string(), "1".to_string()),
        ("archive".to_string(), "false".to_string()),
        ("mooc2".to_string(), "1".to_string()),
    ];

    let resp = match cx.get(RECORD_DETAIL_URL, &detail_query, &[], 20).await {
        Ok(r) => r,
        Err(e) => {
            log::warn!("获取章节检测作答详情失败: {e}");
            return None;
        }
    };

    let detail = parse_work_record_detail(&resp.text);
    if detail.is_empty() {
        log::warn!("章节检测作答详情解析为空，跳过成绩检查");
        return None;
    }

    let (all_correct, feedback, unknown) = compare_detail_questions(&detail);
    Some(WorkResultInfo {
        all_correct,
        feedback,
        score: latest_score,
        times: latest_times,
        unknown,
    })
}

static RE_RECORD_TIMES: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"viewNum">第(\d+)次"#).unwrap());
static RE_RECORD_SCORES: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"viewScore">([\d.]+)分"#).unwrap());

fn parse_work_record_list(html_text: &str) -> Vec<(i64, f64)> {
    let times_owned: Vec<String> = RE_RECORD_TIMES
        .captures_iter(html_text)
        .map(|m| m[1].to_string())
        .collect();
    let mut scores: Vec<String> = RE_RECORD_SCORES
        .captures_iter(html_text)
        .map(|m| m[1].to_string())
        .collect();
    if times_owned.len() != scores.len() {
        log::warn!(
            "作答记录次数/成绩数量不匹配({}/{}), 成绩按0处理",
            times_owned.len(),
            scores.len()
        );
        scores = vec!["0".to_string(); times_owned.len()];
    }
    times_owned
        .iter()
        .zip(scores.iter())
        .filter_map(|(t, s)| match (t.parse::<i64>(), s.parse::<f64>()) {
            (Ok(ti), Ok(sc)) => Some((ti, sc)),
            _ => None,
        })
        .collect()
}

static RE_Q_BLOCK_OPEN: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"<div class="TiMu[^"]*singleQuesId" data="(\d+)"[^>]*>"#).unwrap()
});
static RE_TM: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"(?s)newZy_TItle">(.*?)</span>(.*?)</div>"#).unwrap());
static RE_TAGS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"<[^>]+>").unwrap());
static RE_WS_COLLAPSE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\s+").unwrap());
static RE_INLINE_SCORE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"本次成绩<i>([\d.]+)</i>分").unwrap());
static MY_ANS_RES: LazyLock<Vec<Regex>> = LazyLock::new(|| build_answer_regexes("我的答案"));
static CORRECT_ANS_RES: LazyLock<Vec<Regex>> =
    LazyLock::new(|| build_answer_regexes("正确答案"));

struct DetailQuestion {
    title: String,
    type_label: String,
    my_answer: String,
    correct_answer: String,
    parse_ok: bool,
}

fn build_answer_regexes(label: &str) -> Vec<Regex> {
    let patterns = [
        format!(
            r#"{label}[:：]</span>\s*<div class="fl answerCon">\s*(.*?)\s*</div>"#
        ),
        format!(
            r#"{label}[:：]\s*</span>\s*<div[^>]*class="[^"]*answerCon[^"]*"[^>]*>\s*(.*?)\s*</div>"#
        ),
        format!(r#"{label}[:：]\s*</span>\s*<span[^>]*>\s*(.*?)\s*</span>"#),
    ];
    patterns
        .into_iter()
        .map(|p| Regex::new(&format!("(?s){p}")).unwrap())
        .collect()
}

fn strip_html_tags(s: &str) -> String {
    RE_TAGS.replace_all(s, "").into_owned()
}

fn extract_detail_answer(qb: &str, regexes: &[Regex]) -> Option<String> {
    for re in regexes {
        if let Some(caps) = re.captures(qb) {
            let inner = strip_html_tags(&caps[1]);
            return Some(inner.trim().to_string());
        }
    }
    None
}

fn parse_work_record_detail(html_text: &str) -> Vec<DetailQuestion> {
    let mut questions = Vec::new();
    for caps in RE_Q_BLOCK_OPEN.captures_iter(html_text) {
        let whole = caps.get(0).unwrap();
        let body_start = whole.end();
        // Equivalent of non-greedy `(.*?)(?=<div class="TiMu|$)` without lookaround:
        // stop at the next literal `<div class="TiMu` marker or end of input.
        let body_end = html_text[body_start..]
            .find("<div class=\"TiMu")
            .map(|off| body_start + off)
            .unwrap_or(html_text.len());
        let qb = &html_text[body_start..body_end];

        let (type_label, title) = if let Some(tm) = RE_TM.captures(qb) {
            let tl = strip_html_tags(&tm[1]).trim().to_string();
            let raw_title = strip_html_tags(&tm[2]);
            let t = RE_WS_COLLAPSE.replace_all(&raw_title, " ").trim().to_string();
            (tl, t)
        } else {
            (String::new(), String::new())
        };

        let my_raw = extract_detail_answer(qb, &MY_ANS_RES);
        let correct_raw = extract_detail_answer(qb, &CORRECT_ANS_RES);
        let parse_ok = my_raw.is_some() && correct_raw.is_some();
        questions.push(DetailQuestion {
            title,
            type_label,
            my_answer: my_raw.unwrap_or_default(),
            correct_answer: correct_raw.unwrap_or_default(),
            parse_ok,
        });
    }
    questions
}

fn extract_inline_score(html: &str) -> f64 {
    RE_INLINE_SCORE
        .captures(html)
        .and_then(|m| m[1].parse::<f64>().ok())
        .unwrap_or(0.0)
}

fn compare_detail_questions(detail: &[DetailQuestion]) -> (bool, Vec<String>, usize) {
    let mut feedback = Vec::new();
    let mut all_correct = true;
    let mut unknown = 0usize;
    for q in detail {
        if !q.parse_ok {
            unknown += 1;
            all_correct = false;
            continue;
        }
        let my_ans = q.my_answer.trim();
        let correct_ans = q.correct_answer.trim();
        if normalize_answer_text(my_ans) != normalize_answer_text(correct_ans) {
            all_correct = false;
            let my_disp = if my_ans.is_empty() { "(空)" } else { my_ans };
            let cor_disp = if correct_ans.is_empty() { "(空)" } else { correct_ans };
            feedback.push(format!(
                "- 题目：{}\n  题型：{}\n  你的上次答案：{}\n  正确答案：{}",
                q.title, q.type_label, my_disp, cor_disp
            ));
        }
    }
    (all_correct, feedback, unknown)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_work_html() -> &'static str {
        r##"
<!DOCTYPE html>
<html>
<head><title>work</title></head>
<body>
<form id="workForm">
  <input type="hidden" name="workId" value="111">
  <input type="hidden" name="workAnswerId" value="222">
  <input type="hidden" name="answerwqbid" value="999,">
  <input type="hidden" name="answer123" value="bad">
  <input type="hidden" name="AnswerCase" value="keptUpper">
  <input type="hidden" name="courseId" value="10">
  <input type="hidden" name="courseId" value="20">
  <input type="hidden" value="no-name">

  <div class="singleQuesId" data="123">
    <div class="TiMu" data="0"></div>
    <div class="Zy_TItle"><p>1、下列哪项正确\r\n</p><img src="https://img.example.com/a.png"><span>？</span></div>
    <ul>
      <li aria-label="B. 香蕉 选择">ignored</li>
      <li>A. 苹果</li>
      <li aria-label="C. 橙子"></li>
    </ul>
  </div>

  <div class="singleQuesId" data="124">
    <div class="TiMu" data="1"></div>
    <div class="Zy_TItle">多选题题干</div>
    <ul><li>B. 乙</li><li>A. 甲</li></ul>
  </div>

  <div class="singleQuesId" data="125">
    <div class="TiMu" data="99"></div>
    <div class="Zy_TItle">未知题型</div>
  </div>
</form>
</body>
</html>
"##
    }

    #[test]
    fn test_decode_questions_info_fields_and_questions() {
        let html = sample_work_html().replace("\\r\\n", "\r\n\t");
        let decoded = decode_questions_info(&html).unwrap();

        let get = |k: &str| {
            decoded
                .form_fields
                .iter()
                .find(|(key, _)| key == k)
                .map(|(_, v)| v.as_str())
        };

        assert_eq!(get("workId"), Some("111"));
        assert_eq!(get("workAnswerId"), Some("222"));
        assert_eq!(get("AnswerCase"), Some("keptUpper"));
        assert_eq!(get("courseId"), Some("20")); // last in DOM wins
        assert_eq!(get("answer123"), None);
        assert_eq!(get("answerwqbid"), Some("123,124,125,"));
        assert!(!decoded.form_fields.iter().any(|(k, _)| k.is_empty()));

        assert_eq!(decoded.questions.len(), 3);
        let q0 = &decoded.questions[0];
        assert_eq!(q0.id, "123");
        assert_eq!(q0.kind, "single");
        assert_eq!(
            q0.title,
            "1、下列哪项正确<img src=\"https://img.example.com/a.png\">？"
        );
        // "C. 橙子" aria-label (non-empty), sorted by codepoint, suffix 选择 stripped
        assert_eq!(q0.options, "A. 苹果\nB. 香蕉\nC. 橙子");
        assert_eq!(
            q0.answer_field.get("answertype123"),
            Some(&Value::String("0".into()))
        );
        assert_eq!(
            q0.answer_field.get("answer123"),
            Some(&Value::String("".into()))
        );

        assert_eq!(decoded.questions[1].kind, "multiple");
        assert_eq!(decoded.questions[1].options, "A. 甲\nB. 乙");
        assert_eq!(decoded.questions[2].kind, "unknown");
        assert_eq!(decoded.questions[2].options, "");
        assert_eq!(
            decoded.questions[2]
                .answer_field
                .get("answertype125")
                .and_then(|v| v.as_str()),
            Some("99")
        );
    }

    #[test]
    fn test_decode_missing_form_and_type_codes() {
        assert!(decode_questions_info("<html><body><p>no form</p></body></html>").is_err());
        assert_eq!(question_type_name("0"), "single");
        assert_eq!(question_type_name("1"), "multiple");
        assert_eq!(question_type_name("2"), "completion");
        assert_eq!(question_type_name("3"), "judgement");
        assert_eq!(question_type_name("4"), "shortanswer");
        assert_eq!(question_type_name("5"), "unknown");
        assert_eq!(question_type_name(""), "unknown");
    }

    #[test]
    fn test_decode_empty_questions_answerwqbid() {
        let html = r#"<form><input name="x" value="1"></form>"#;
        let decoded = decode_questions_info(html).unwrap();
        assert!(decoded.questions.is_empty());
        assert_eq!(
            decoded
                .form_fields
                .iter()
                .find(|(k, _)| k == "answerwqbid")
                .map(|(_, v)| v.as_str()),
            Some(",")
        );
    }

    #[test]
    fn test_convert_single_and_multiple_matching() {
        // Single: prefix stripped then subsequence match.
        assert_eq!(
            convert_res_to_answer("single", "B. 香蕉", "A. 苹果\nB. 香蕉\nC. 橙子", false),
            "B"
        );
        // Single: similarity fallback when subsequence fails.
        let sim = convert_res_to_answer("single", "苹果", "A. 苹果手机\nB. 香蕉\nC. 橙子", false);
        assert_eq!(sim, "A");

        // Multiple: dedup + sort letters even if res order is reversed or duplicated.
        assert_eq!(
            convert_res_to_answer(
                "multiple",
                "香蕉\n苹果\n香蕉",
                "A. 苹果\nB. 香蕉\nC. 橙子",
                false
            ),
            "AB"
        );
        // Empty after cleaning matches first option via subsequence (Python parity).
        assert_eq!(
            convert_res_to_answer("single", "A.", "A. 苹果\nB. 香蕉", false),
            "A"
        );
        assert_eq!(
            convert_res_to_answer("judgement", "对", "", true),
            "true"
        );
        assert_eq!(
            convert_res_to_answer("judgement", "错", "", false),
            "false"
        );
        assert_eq!(
            convert_res_to_answer("completion", "第一空\n第二空", "", false),
            "第一空\n第二空"
        );
    }

    #[test]
    fn test_random_answer_invariants() {
        for _ in 0..50 {
            let single = random_answer("A. x\nB. y\nC. z", "single");
            assert!(["A", "B", "C"].contains(&single.as_str()));

            let multi = random_answer("A. x\nB. y\nC. z\nD. w", "multiple");
            assert!(multi.chars().count() >= 2 && multi.chars().count() <= 4);
            assert!(multi.chars().zip(multi.chars().skip(1)).all(|(a, b)| a <= b));
            for ch in multi.chars() {
                assert!(['A', 'B', 'C', 'D'].contains(&ch));
            }

            let j = random_answer("A. 对\nB. 错", "judgement");
            assert!(j == "true" || j == "false");
        }
        assert_eq!(random_answer("答案一", "completion"), "");
        assert_eq!(random_answer("", "single"), "");
        assert_eq!(random_answer("", "multiple"), "");
    }

    #[test]
    fn test_py_flag_decision_and_form_assembly() {
        // Save-only config always wins.
        assert_eq!(decide_py_flag("1", true, 100.0, 0.8, 5), "1");
        // Manual mode forces submit when submit enabled.
        assert_eq!(decide_py_flag("", true, 10.0, 0.8, 0), "");
        // Full coverage submits.
        assert_eq!(decide_py_flag("", false, 80.0, 0.8, 0), "");
        assert_eq!(decide_py_flag("", false, 79.99, 0.8, 0), "1");
        // Rollback forces submit during redo rounds.
        assert_eq!(decide_py_flag("", false, 10.0, 0.8, 1), "");

        let base = vec![
            ("workId".to_string(), "111".to_string()),
            ("workAnswerId".to_string(), "222".to_string()),
            ("answerwqbid".to_string(), "1,2,".to_string()),
            ("pyFlag".to_string(), "old".to_string()),
        ];
        let items = vec![
            FormAnswerItem {
                id: "1".into(),
                answer: "A".into(),
                type_code: "0".into(),
                is_cover: true,
            },
            FormAnswerItem {
                id: "2".into(),
                answer: "BC".into(),
                type_code: "1".into(),
                is_cover: false,
            },
        ];

        // Save mode blanks non-cover (random) answers only.
        let save_form = build_submit_form(&base, &items, "1");
        assert_eq!(get_form_field(&save_form, "pyFlag"), Some("1"));
        assert_eq!(get_form_field(&save_form, "answer1"), Some("A"));
        assert_eq!(get_form_field(&save_form, "answer2"), Some(""));
        assert_eq!(get_form_field(&save_form, "answertype1"), Some("0"));
        assert_eq!(get_form_field(&save_form, "answertype2"), Some("1"));
        assert_eq!(get_form_field(&save_form, "workAnswerId"), Some("222"));
        assert_eq!(get_form_field(&save_form, "answerwqbid"), Some("1,2,"));
        assert_eq!(save_form.iter().filter(|(k, _)| k == "pyFlag").count(), 1);
        assert!(!save_form.iter().any(|(k, _)| k.starts_with("answerSource")));

        // Submit mode includes random answers too.
        let submit_form = build_submit_form(&base, &items, "");
        assert_eq!(get_form_field(&submit_form, "pyFlag"), Some(""));
        assert_eq!(get_form_field(&submit_form, "answer1"), Some("A"));
        assert_eq!(get_form_field(&submit_form, "answer2"), Some("BC"));
    }

    #[test]
    fn test_parse_work_record_list() {
        let html = r#"<div class="viewNum">第0次</div><div class="viewScore">80.5分</div>
                     <div class="viewNum">第1次</div><div class="viewScore">100分</div>"#;
        let records = parse_work_record_list(html);
        assert_eq!(records, vec![(0, 80.5), (1, 100.0)]);

        // Mismatched score count resets scores to 0.
        let mismatched = r#"<span class="viewNum">第0次</span><span class="viewNum">第1次</span>"#;
        assert_eq!(parse_work_record_list(mismatched), vec![(0, 0.0), (1, 0.0)]);
        assert!(parse_work_record_list("<p>nothing</p>").is_empty());
    }

    #[test]
    fn test_parse_work_record_detail_and_compare() {
        let html = r##"
<div class="TiMu singleQuesId" data="1"><span class="newZy_TItle">单选题</span><div>1 + 1 = ?</div>
  <span>我的答案:</span><div class="fl answerCon"> <b>B</b> </div>
  <span>正确答案:</span><div class="fl answerCon">A</div>
</div>
<div class="TiMu extra singleQuesId" data="2"><span class="newZy_TItle"><b>判断题</b></span><div>太阳从西边升起</div>
  <span>我的答案：</span><div class="other answerCon wrap"> false </div>
  <span>正确答案：</span><span>错</span>
</div>
<div class="TiMu singleQuesId" data="3"><span class="newZy_TItle">填空题</span><div>首都</div>
  <span>我的答案:</span><div class="fl answerCon">北京</div>
</div>
"##;
        let detail = parse_work_record_detail(html);
        assert_eq!(detail.len(), 3);
        assert_eq!(detail[0].title, "1 + 1 = ?");
        assert_eq!(detail[0].type_label, "单选题");
        assert_eq!(detail[0].my_answer, "B");
        assert!(detail[0].parse_ok);
        // Pattern 2 div and pattern 3 span (plus 错 == false via normalize_answer_text).
        assert_eq!(detail[1].my_answer, "false");
        assert_eq!(detail[1].correct_answer, "错");
        assert!(detail[1].parse_ok);
        assert_eq!(detail[2].my_answer, "北京");
        assert!(!detail[2].parse_ok);

        let (all_correct, feedback, unknown) = compare_detail_questions(&detail);
        assert!(!all_correct);
        assert_eq!(unknown, 1);
        assert_eq!(feedback.len(), 1);
        assert_eq!(
            feedback[0],
            "- 题目：1 + 1 = ?\n  题型：单选题\n  你的上次答案：B\n  正确答案：A"
        );

        // Score extraction for fallback HTML.
        assert_eq!(extract_inline_score("<div>本次成绩<i>95.5</i>分</div>"), 95.5);
        assert_eq!(extract_inline_score("no score"), 0.0);
    }

    #[test]
    fn test_work_page_query_params() {
        let course = Course {
            id: "1".into(),
            info: String::new(),
            roleid: String::new(),
            clazz_id: "clazz-9".into(),
            course_id: "course-7".into(),
            cpi: "course-cpi".into(),
            title: String::new(),
            desc: String::new(),
            teacher: String::new(),
        };
        let job = Job {
            kind: "workid".into(),
            jobid: "work-12345".into(),
            enc: "card-enc".into(),
            ..Job::default()
        };
        let mut info = JobInfo::default();
        info.knowledgeid = serde_json::json!(555);
        info.ktoken = serde_json::json!("tok123");
        info.cpi = serde_json::json!("job-cpi");

        let q = work_page_query(&course, &job, &info);
        assert_eq!(
            get_form_field(&q, "workId"),
            Some("12345")
        );
        assert_eq!(get_form_field(&q, "jobid"), Some("work-12345"));
        assert_eq!(get_form_field(&q, "originJobId"), Some("work-12345"));
        assert_eq!(get_form_field(&q, "knowledgeid"), Some("555"));
        assert_eq!(get_form_field(&q, "ktoken"), Some("tok123"));
        assert_eq!(get_form_field(&q, "cpi"), Some("job-cpi"));
        assert_eq!(get_form_field(&q, "clazzId"), Some("clazz-9"));
        assert_eq!(get_form_field(&q, "courseid"), Some("course-7"));
        assert_eq!(get_form_field(&q, "enc"), Some("card-enc"));
        assert_eq!(q.len(), 15);
    }
}
