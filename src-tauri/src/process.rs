//! Course auto sign-in (`sign_in_course`) and chapter learning-count increment
//! (`increase_chapter_learning_count`), faithful to `api/process.py` and
//! `api/base.py` (spec `03-tiku-config-misc.md` §§5–6, `02-jobs-fonts.md` §4.4).

use std::sync::LazyLock;
use std::time::Duration;

use anyhow::{anyhow, Context};
use regex::Regex;
use serde_json::{json, Value};
use tokio_util::sync::CancellationToken;

use crate::cipher::now_millis;
use crate::client::Chaoxing;
use crate::models::{py_str, value_truthy, Course, Point};

/// `SIGN_ACTIVITY_TYPES = {str(int(ActivityType.SIGNIN)), "sign"}`.
pub const SIGN_ACTIVITY_TYPES: [&str; 2] = ["2", "sign"];

/// `ActivityStatus.ACTIVE = 1`.
pub const ACTIVITY_STATUS_ACTIVE: i64 = 1;

/// `SIGN_DONE_TEXTS` — full-text equality set after normalization.
pub const SIGN_DONE_TEXTS: [&str; 6] = [
    "success",
    "successful",
    "签到成功",
    "已经签到",
    "您已经签到",
    "已签到",
];

/// `SIGN_TEXT_PUNCT = ".!。！,，;； \t\r\n"`.
pub const SIGN_TEXT_PUNCT: &str = ".!。！,，;； \t\r\n";

const SETLOG_RE_SRC: &str = r#"<script[^>]+src="(https://fystat-ans\.chaoxing\.com/log/setlog[^"]+)"#;

static SETLOG_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(SETLOG_RE_SRC).expect("valid setlog regex"));

/// Matches Python `sign_succeeded(result)`:
/// `str(result or '').strip().lower().strip(SIGN_TEXT_PUNCT)` in `SIGN_DONE_TEXTS`.
/// Exact equality (never substring) so `"unsuccessful"` is NOT treated as success.
pub fn sign_succeeded(result: &str) -> bool {
    let lowered = result.trim().to_lowercase();
    let text = lowered.trim_matches(|c: char| SIGN_TEXT_PUNCT.contains(c));
    SIGN_DONE_TEXTS.contains(&text)
}

/// Matches Python `sec2time(seconds)` from `api/process.py` (spec §5.3).
pub fn sec2time(seconds: i64) -> String {
    let hours = seconds / 3600;
    let minutes = (seconds % 3600) / 60;
    let secs = seconds % 60;
    if hours > 0 {
        format!("{hours}:{minutes:02}:{secs:02}")
    } else if seconds > 0 {
        format!("{minutes:02}:{secs:02}")
    } else {
        "--:--".to_string()
    }
}

/// A pending sign-in activity: raw `activeId` JSON value (used verbatim for query
/// serialization) plus its display name.
#[derive(Debug, Clone)]
pub struct PendingSignActivity {
    pub active_id: Value,
    pub name: String,
}

/// Pure filter matching `pending_sign_activities(activities)` in `api/process.py`.
///
/// - `activeType`: Python `str(item.get("activeType"))` in `{"2", "sign"}`
///   (JSON integer `2`, string `"2"`, or string `"sign"`).
/// - `status`: Python `status != 1` (integer `1` or boolean `true` pass — in Python
///   `True == 1` — string `"1"` fails).
/// - `activeId`: must be Python-truthy (`None`, `0`, `""` are skipped).
/// - `name`: `item.get("name", "签到")` (only affects logs).
pub fn pending_sign_activities(activities: &[Value]) -> Vec<PendingSignActivity> {
    let mut pending = Vec::new();
    for item in activities {
        let Some(obj) = item.as_object() else {
            continue;
        };
        let type_ok = match obj.get("activeType") {
            Some(Value::String(s)) => SIGN_ACTIVITY_TYPES.contains(&s.as_str()),
            // Python str(2) == "2", but str(2.0) == "2.0" (not in set).
            Some(Value::Number(n)) => n.is_i64() && n.as_i64() == Some(2),
            _ => false,
        };
        if !type_ok {
            continue;
        }
        let status_ok = match obj.get("status") {
            Some(Value::Number(n)) => n.is_i64() && n.as_i64() == Some(ACTIVITY_STATUS_ACTIVE),
            Some(Value::Bool(b)) => *b,
            _ => false,
        };
        if !status_ok {
            continue;
        }
        let active_id = obj.get("activeId").cloned().unwrap_or(Value::Null);
        if !value_truthy(&active_id) {
            let name = obj.get("name").map(py_str).unwrap_or_else(|| "None".to_string());
            log::warn!("签到活动缺少 activeId, 已跳过: {name}");
            continue;
        }
        let name = match obj.get("name") {
            None => "签到".to_string(),
            Some(v) => py_str(v),
        };
        pending.push(PendingSignActivity { active_id, name });
    }
    pending
}

/// Query params for `get_activity_list` (note `classId` with capital `I`).
pub fn activity_list_query(fid: &str, course: &Course, timestamp_ms: &str) -> Vec<(String, String)> {
    vec![
        ("fid".into(), fid.into()),
        ("courseId".into(), course.course_id.clone()),
        ("classId".into(), course.clazz_id.clone()),
        ("showNotStartedActive".into(), "0".into()),
        ("_".into(), timestamp_ms.into()),
    ]
}

/// Query params for `preSign` (`activePrimaryId`, `uid` from `get_uid`).
pub fn pre_sign_query(
    uid: &str,
    course: &Course,
    active_id_str: &str,
) -> Vec<(String, String)> {
    vec![
        ("general".into(), "1".into()),
        ("sys".into(), "1".into()),
        ("ls".into(), "1".into()),
        ("appType".into(), "15".into()),
        ("tid".into(), String::new()),
        ("ut".into(), "s".into()),
        ("uid".into(), uid.into()),
        ("activePrimaryId".into(), active_id_str.into()),
        ("courseId".into(), course.course_id.clone()),
        ("classId".into(), course.clazz_id.clone()),
    ]
}

/// Query params for `stuSignajax` (`sign_in_normal` with auto-sign defaults).
pub fn sign_in_normal_query(
    uid: &str,
    fid: &str,
    course: &Course,
    active_id_str: &str,
) -> Vec<(String, String)> {
    vec![
        ("activeId".into(), active_id_str.into()),
        ("uid".into(), uid.into()),
        ("fid".into(), fid.into()),
        ("courseId".into(), course.course_id.clone()),
        ("classId".into(), course.clazz_id.clone()),
        ("clientip".into(), String::new()),
        ("objectId".into(), "aaa".into()),
        ("name".into(), String::new()),
        ("useragent".into(), String::new()),
        ("latitude".into(), "-1".into()),
        ("longitude".into(), "-1".into()),
        ("appType".into(), "15".into()),
    ]
}

/// `Chaoxing.get_activity_list` (spec §6.4 (1)).
async fn get_activity_list(cx: &Chaoxing, course: &Course) -> anyhow::Result<Vec<Value>> {
    let url = "https://mobilelearn.chaoxing.com/v2/apis/active/student/activelist";
    let ts = now_millis().to_string();
    let query = activity_list_query(&cx.get_fid(), course, &ts);
    // Note: cx.get uses the shared Chaoxing session (cookies + headers). Unlike
    // Python's `allow_redirects=False`, the shared client follows redirects; a
    // non-200 status still returns an empty list per spec.
    let resp = cx.get(url, &query, &[], 5).await?;
    if resp.status != 200 {
        log::error!("Failed to get activity list, return code: {}", resp.status);
        return Ok(Vec::new());
    }
    let data: Value = resp.json().context("activity list JSON decode failed")?;
    if data.get("result") != Some(&json!(1)) {
        log::error!(
            "Unknown status: {} {}",
            py_str(data.get("result").unwrap_or(&Value::Null)),
            py_str(data.get("errorMsg").unwrap_or(&Value::Null))
        );
        return Ok(Vec::new());
    }
    data.get("data")
        .and_then(|d| d.get("activeList"))
        .and_then(|v| v.as_array())
        .cloned()
        .ok_or_else(|| anyhow!("activity list response missing data.activeList array"))
}

/// `Chaoxing.pre_sign` (spec §6.4 (2)): non-200 logs error but returns body text.
async fn pre_sign(
    cx: &Chaoxing,
    course: &Course,
    active_id_str: &str,
) -> anyhow::Result<String> {
    let uid = cx.get_uid()?;
    let query = pre_sign_query(&uid, course, active_id_str);
    let resp = cx
        .get(
            "https://mobilelearn.chaoxing.com/newsign/preSign",
            &query,
            &[],
            5,
        )
        .await?;
    if resp.status != 200 {
        log::error!(
            "Failed to get sign in, return code: {} message: {}",
            resp.status,
            resp.text
        );
    }
    Ok(resp.text)
}

/// `Chaoxing.sign_in_normal` with default `NORMAL` sign type (spec §6.4 (3)):
/// no simulated location, no gesture path, no third-party bypass. Position and
/// gesture activities are passed straight to the server and judged by its text.
async fn sign_in_normal(
    cx: &Chaoxing,
    course: &Course,
    active_id_str: &str,
) -> anyhow::Result<String> {
    let uid = cx.get_uid()?;
    let fid = cx.get_fid();
    let query = sign_in_normal_query(&uid, &fid, course, active_id_str);
    let resp = cx
        .get(
            "https://mobilelearn.chaoxing.com/pptSign/stuSignajax",
            &query,
            &[],
            5,
        )
        .await?;
    if resp.status != 200 {
        log::error!(
            "Failed to get sign in, return code: {} message: {}",
            resp.status,
            resp.text
        );
    }
    Ok(resp.text)
}

/// Complete all currently ongoing sign-in activities for one course
/// (`api/process.py` `sign_in_course`).
///
/// Return value: the number of sign-in activities in this run whose server
/// response text passed [`sign_succeeded`] (`signed` in Python). This is **not**
/// the number of attempted activities (Python's docstring says "实际发起签到的次数",
/// but its code returns `signed`). Returns `0` if fetching the activity list
/// fails or there are no ongoing sign-in activities.
///
/// Only activities with sign type (`activeType` `2`/`"2"`/`"sign"`) and ongoing
/// status (`status` == 1 / true) and a truthy `activeId` are processed. For each,
/// `preSign` then `stuSignajax` are called serially; exceptions on one activity
/// are logged and do not stop the remaining activities.
pub async fn sign_in_course(cx: &Chaoxing, course: &Course) -> i32 {
    let activities = match get_activity_list(cx, course).await {
        Ok(list) => list,
        Err(e) => {
            log::error!("课程 [{}] 获取活动列表失败: {e}", course.title);
            return 0;
        }
    };

    let pending = pending_sign_activities(&activities);
    if pending.is_empty() {
        log::info!("课程 [{}] 没有进行中的签到活动", course.title);
        return 0;
    }

    let mut signed: i32 = 0;
    for activity in pending {
        let active_id_str = py_str(&activity.active_id);
        log::info!(
            "课程 [{}] 正在签到: {} (activeId={})",
            course.title,
            activity.name,
            active_id_str
        );
        let result = async {
            // pre_sign return value is ignored (matches Python), but errors propagate.
            pre_sign(cx, course, &active_id_str).await?;
            sign_in_normal(cx, course, &active_id_str).await
        }
        .await;
        let text = match result {
            Ok(t) => t,
            Err(e) => {
                log::error!("课程 [{}] 签到异常: {e}", course.title);
                continue;
            }
        };
        if sign_succeeded(&text) {
            signed += 1;
            log::info!("课程 [{}] 签到完成: {}", course.title, text);
        } else {
            log::warn!("课程 [{}] 签到未成功, 服务端返回: {}", course.title, text);
        }
    }

    signed
}

/// Query params for `studentstudyAjax` chapter page fetch (spec §5.2 / §4.3).
/// Note `clazzid` is all-lowercase here (unlike `classId` in sign endpoints).
pub fn studentstudy_ajax_query(course: &Course, point: &Point) -> Vec<(String, String)> {
    vec![
        ("courseId".into(), course.course_id.clone()),
        ("clazzid".into(), course.clazz_id.clone()),
        ("chapterId".into(), point.id.clone()),
        ("cpi".into(), course.cpi.clone()),
        ("verificationcode".into(), String::new()),
        ("mooc2".into(), "1".into()),
        ("microTopicId".into(), "0".into()),
        ("editorPreview".into(), "0".into()),
    ]
}

/// Extract the first matching `setlog` URL from HTML (`_extract_and_send_setlog`).
pub fn extract_setlog_url(html: &str) -> Option<String> {
    SETLOG_RE
        .captures(html)
        .and_then(|c| c.get(1))
        .map(|m| m.as_str().to_string())
}

/// 21-digit decimal string in `[10^20, 10^21)` (`secrets.randbelow(10**21 - 10**20) + 10**20`).
pub fn random_jsonp_number() -> String {
    use rand::Rng;
    let mut rng = rand::thread_rng();
    let mut s = String::with_capacity(21);
    s.push(char::from(b'1' + rng.gen_range(0..9) as u8));
    for _ in 1..21 {
        s.push(char::from(b'0' + rng.gen_range(0..10) as u8));
    }
    s
}

/// Pure builder for monitor heartbeat query (`_send_monitor_heartbeat` params).
pub fn monitor_query(
    fid: &str,
    version_ts: &str,
    jsoncallback: &str,
    t_ts: &str,
) -> Vec<(String, String)> {
    vec![
        ("version".into(), version_ts.into()),
        ("refer".into(), "http://i.mooc.chaoxing.com".into()),
        ("from".into(), String::new()),
        ("fid".into(), fid.into()),
        ("jsoncallback".into(), jsoncallback.into()),
        ("t".into(), t_ts.into()),
    ]
}

/// Pure builder for monitor `Referer` header URL.
pub fn monitor_referer(course: &Course, point: &Point) -> String {
    format!(
        "https://mooc1.chaoxing.com/mycourse/studentstudy?chapterId={}&courseId={}&clazzid={}&cpi={}&mooc2=1",
        point.id, course.course_id, course.clazz_id, course.cpi
    )
}

/// `_send_monitor_heartbeat`: non-critical JSONP GET, errors logged and ignored.
async fn send_monitor_heartbeat(cx: &Chaoxing, course: &Course, point: &Point) {
    let version = now_millis().to_string();
    let callback = format!("jsonp{}", random_jsonp_number());
    let t = now_millis().to_string();
    let query = monitor_query(&cx.get_fid(), &version, &callback, &t);
    let referer = monitor_referer(course, point);
    match cx
        .get(
            "https://detect.chaoxing.com/api/monitor",
            &query,
            &[("Referer", referer.as_str())],
            5,
        )
        .await
    {
        Ok(resp) => {
            log::debug!("Monitor heartbeat sent -> {}", resp.status);
        }
        Err(e) => {
            log::debug!("Monitor heartbeat failed (non-critical): {e}");
        }
    }
}

/// `_extract_and_send_setlog`: non-critical GET of full setlog URL with its
/// embedded query string untouched (no extra query params passed).
async fn send_setlog(cx: &Chaoxing, html: &str) {
    let Some(url) = extract_setlog_url(html) else {
        log::debug!("未在响应中找到 setlog URL");
        return;
    };
    match cx.get(&url, &[], &[], 5).await {
        Ok(resp) => log::debug!("Setlog sent -> {}", resp.status),
        Err(e) => log::debug!("Setlog failed (non-critical): {e}"),
    }
}

/// `Chaoxing._access_chapter_for_count`: `GET studentstudyAjax` with `timeout=8`.
/// Returns `Ok(Some(html))` on HTTP 200 with non-empty text, `Ok(None)` on non-200
/// (or empty text, treated as falsy just like Python), and `Err` on request error.
async fn access_chapter_for_count(
    cx: &Chaoxing,
    course: &Course,
    point: &Point,
) -> anyhow::Result<Option<String>> {
    let query = studentstudy_ajax_query(course, point);
    let resp = cx
        .get(
            "https://mooc1.chaoxing.com/mooc-ans/mycourse/studentstudyAjax",
            &query,
            &[],
            8,
        )
        .await?;
    if resp.status != 200 {
        log::error!("章节访问失败 -> [{}]{}", resp.status, point.title);
        return Ok(None);
    }
    log::info!("章节访问成功 -> {}", point.title);
    if resp.text.is_empty() {
        Ok(None)
    } else {
        Ok(Some(resp.text))
    }
}

/// Increase chapter learning count for one course by round-robin visiting its
/// chapter pages (`Chaoxing.increase_chapter_learning_count` in spec §5.2 and
/// `02-jobs-fonts.md` §4.4).
///
/// - `total` is the **course-level cumulative** count of completed chapter visits
///   (all `points` are visited round-robin, including already-finished ones, until
///   `total >= target_count`). Empty `points` or `target_count <= 0` return `Ok(0)`.
/// - Each visit: rate limit (`0.5s` + random up to `0.2s`, matching
///   `RateLimiter(0.5)` + `limit_rate(random_min=0, random_max=0.2)`), GET
///   `studentstudyAjax`. On failure (request error, non-200 or empty HTML):
///   `consecutive_failures += 1` and move to the next point immediately (no 30s
///   sleep). At `10` consecutive failures, returns `Err` (Python returns
///   `StudyResult.ERROR` and aborts this course's count task).
/// - On a non-empty HTML response: `consecutive_failures = 0`, fire `setlog` URL
///   if present (non-critical), send monitor heartbeat #1, sleep 30s
///   (interruptible via `cancel`), send monitor heartbeat #2, `total += 1`.
/// - Returns `Ok(count_so_far)` on normal completion or when `cancel` fires
///   (the 30s sleep is cancelled immediately via `tokio::select!`).
pub async fn increase_chapter_learning_count(
    cx: &Chaoxing,
    course: &Course,
    points: &[Point],
    target_count: i64,
    cancel: &CancellationToken,
) -> anyhow::Result<i64> {
    log::info!(
        "开始增加章节学习次数, 目标总次数: {}, 章节数: {}",
        target_count,
        points.len()
    );
    if points.is_empty() {
        log::warn!("章节列表为空, 跳过章节学习次数增加");
        return Ok(0);
    }

    let mut total: i64 = 0;
    let mut consecutive_failures: i64 = 0;
    const MAX_CONSECUTIVE_FAILURES: i64 = 10;

    while total < target_count {
        for point in points {
            if cancel.is_cancelled() {
                log::info!("章节学习次数增加已取消, 当前完成: {}/{}", total, target_count);
                return Ok(total);
            }
            if total >= target_count {
                break;
            }

            // RateLimiter(0.5) with limit_rate(random_time=True, random_min=0, random_max=0.2).
            tokio::select! {
                _ = cancel.cancelled() => {
                    return Ok(total);
                }
                _ = cx.limit_rate(0.5, 0.2) => {}
            }

            let html_opt = match access_chapter_for_count(cx, course, point).await {
                Ok(opt) => opt,
                Err(e) => {
                    log::error!("章节访问异常 [{}]: {e}", point.title);
                    None
                }
            };
            let Some(html) = html_opt else {
                log::error!("章节学习次数增加失败, 当前章节: {}", point.title);
                consecutive_failures += 1;
                if consecutive_failures >= MAX_CONSECUTIVE_FAILURES {
                    log::error!(
                        "章节学习次数增加连续失败 {} 次, 终止任务",
                        consecutive_failures
                    );
                    return Err(anyhow!(
                        "章节学习次数增加连续失败 {} 次, 终止任务 (课程 [{}], 已完成 {}/{})",
                        consecutive_failures,
                        course.title,
                        total,
                        target_count
                    ));
                }
                continue;
            };

            consecutive_failures = 0;

            // 1. setlog script URL (non-critical)
            send_setlog(cx, &html).await;

            // 2. monitor heartbeat #1 (immediate)
            send_monitor_heartbeat(cx, course, point).await;

            // 3. sleep 30s simulating frontend setInterval(fn, 30000), interruptible
            tokio::select! {
                _ = cancel.cancelled() => {
                    log::info!("章节学习次数增加已取消, 当前完成: {}/{}", total, target_count);
                    return Ok(total);
                }
                _ = tokio::time::sleep(Duration::from_secs(30)) => {}
            }

            // 4. monitor heartbeat #2 after 30s
            send_monitor_heartbeat(cx, course, point).await;

            total += 1;
            log::info!("章节学习次数进度: {}/{}", total, target_count);
        }
    }

    log::info!("章节学习次数增加完成, 共完成: {} 次", total);
    Ok(total)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_course() -> Course {
        Course {
            id: "1".into(),
            info: String::new(),
            roleid: String::new(),
            clazz_id: "8888".into(),
            course_id: "7777".into(),
            cpi: "123456".into(),
            title: "测试课程".into(),
            desc: String::new(),
            teacher: String::new(),
        }
    }

    fn sample_point() -> Point {
        Point {
            id: "5555".into(),
            title: "1.1 导论".into(),
            job_count: json!(1),
            has_finished: false,
            need_unlock: false,
        }
    }

    #[test]
    fn sign_succeeded_matches_full_text_only() {
        assert!(sign_succeeded("success"));
        assert!(sign_succeeded(" SUCCESS "));
        assert!(sign_succeeded("successful"));
        assert!(sign_succeeded("签到成功。"));
        assert!(sign_succeeded("！签到成功！！ "));
        assert!(sign_succeeded("已经签到"));
        assert!(sign_succeeded("您已经签到!"));
        assert!(sign_succeeded("已签到\r\n"));

        assert!(!sign_succeeded("unsuccessful"));
        assert!(!sign_succeeded("successfully"));
        assert!(!sign_succeeded(""));
        assert!(!sign_succeeded("   "));
        assert!(!sign_succeeded("您还未签到"));
        assert!(!sign_succeeded("距离太远，无法签到"));
        assert!(!sign_succeeded("手势错误"));
    }

    #[test]
    fn sec2time_formats_like_python() {
        assert_eq!(sec2time(0), "--:--");
        assert_eq!(sec2time(-5), "--:--");
        assert_eq!(sec2time(59), "00:59");
        assert_eq!(sec2time(65), "01:05");
        assert_eq!(sec2time(3600), "1:00:00");
        assert_eq!(sec2time(3661), "1:01:01");
    }

    #[test]
    fn pending_filters_type_status_and_falsy_id() {
        let activities = vec![
            json!({"activeType": 2, "status": 1, "activeId": 101, "name": "普通签到"}),
            json!({"activeType": "2", "status": 1, "activeId": "102"}),
            json!({"activeType": "sign", "status": true, "activeId": 103, "name": null}),
            json!({"activeType": "sign", "status": 2, "activeId": 104, "name": "未开始"}),
            json!({"activeType": "sign", "status": "1", "activeId": 105}),
            json!({"activeType": "SIGN", "status": 1, "activeId": 106}),
            json!({"activeType": "4", "status": 1, "activeId": 107}),
            json!({"activeType": 2, "status": 1, "activeId": 0, "name": "零ID"}),
            json!({"activeType": 2, "status": 1, "activeId": "", "name": "空ID"}),
            json!({"activeType": 2, "status": 1, "activeId": null}),
            json!({"activeType": 2, "status": 1}),
            json!(2.0),
        ];
        // Also verify 2.0 float as activeType is rejected (Python str(2.0) = "2.0").
        let mut activities = activities;
        activities.push(json!({"activeType": 2.0, "status": 1, "activeId": 108}));

        let pending = pending_sign_activities(&activities);
        assert_eq!(pending.len(), 3);
        assert_eq!(py_str(&pending[0].active_id), "101");
        assert_eq!(pending[0].name, "普通签到");
        assert_eq!(py_str(&pending[1].active_id), "102");
        assert_eq!(pending[1].name, "签到"); // default when key missing
        assert_eq!(py_str(&pending[2].active_id), "103");
        assert_eq!(pending[2].name, "None"); // JSON null preserved like Python
    }

    #[test]
    fn sign_queries_have_exact_keys_and_casing() {
        let c = sample_course();
        let act_q = activity_list_query("1024", &c, "1700000000000");
        assert_eq!(act_q[2], ("classId".into(), "8888".into()));
        assert!(act_q.iter().all(|(k, _)| k != "clazzid"));
        assert_eq!(act_q[4], ("_".into(), "1700000000000".into()));

        let pre_q = pre_sign_query("u1", &c, "42");
        assert!(pre_q.contains(&("activePrimaryId".into(), "42".into())));
        assert!(pre_q.iter().all(|(k, _)| k != "activeId"));
        assert!(pre_q.contains(&("ut".into(), "s".into())));

        let sign_q = sign_in_normal_query("u1", "1024", &c, "42");
        assert!(sign_q.contains(&("activeId".into(), "42".into())));
        assert!(sign_q.contains(&("objectId".into(), "aaa".into())));
        assert!(sign_q.contains(&("latitude".into(), "-1".into())));
        assert!(sign_q.contains(&("longitude".into(), "-1".into())));
        assert!(sign_q.contains(&("appType".into(), "15".into())));
    }

    #[test]
    fn setlog_regex_extracts_exact_url_without_truncating_query() {
        let html = r#"<html><head>
            <script type="text/javascript" src="https://fystat-ans.chaoxing.com/log/setlog?courseid=7777&encode=abc%3D&xx=1"></script>
            <script src='https://fystat-ans.chaoxing.com/log/setlog?wrong=singlequote'></script>
        </head></html>"#;
        let url = extract_setlog_url(html).expect("setlog url matched");
        assert_eq!(
            url,
            "https://fystat-ans.chaoxing.com/log/setlog?courseid=7777&encode=abc%3D&xx=1"
        );
        assert_eq!(extract_setlog_url("<html>no script</html>"), None);
    }

    #[test]
    fn studentstudy_and_monitor_queries_match_spec() {
        let c = sample_course();
        let p = sample_point();
        let q = studentstudy_ajax_query(&c, &p);
        assert_eq!(q[0], ("courseId".into(), "7777".into()));
        assert_eq!(q[1], ("clazzid".into(), "8888".into())); // lowercase!
        assert_eq!(q[2], ("chapterId".into(), "5555".into()));
        assert_eq!(q[3], ("cpi".into(), "123456".into()));
        assert_eq!(q[4].1, "");
        assert_eq!(q[5].1, "1");
        assert_eq!(q[6].1, "0");
        assert_eq!(q[7].1, "0");

        let referer = monitor_referer(&c, &p);
        assert_eq!(
            referer,
            "https://mooc1.chaoxing.com/mycourse/studentstudy?chapterId=5555&courseId=7777&clazzid=8888&cpi=123456&mooc2=1"
        );

        let mq = monitor_query("1024", "100", "jsonp123", "101");
        assert_eq!(mq[0], ("version".into(), "100".into()));
        assert_eq!(mq[1].1, "http://i.mooc.chaoxing.com");
        assert_eq!(mq[2], ("from".into(), "".into()));
        assert_eq!(mq[3], ("fid".into(), "1024".into()));
        assert_eq!(mq[4], ("jsoncallback".into(), "jsonp123".into()));
        assert_eq!(mq[5], ("t".into(), "101".into()));

        for _ in 0..200 {
            let n = random_jsonp_number();
            assert_eq!(n.len(), 21);
            assert!(n.starts_with(|ch: char| ch != '0'));
            assert!(n.chars().all(|ch| ch.is_ascii_digit()));
        }
    }

    #[tokio::test]
    async fn learning_count_zero_targets_or_empty_points_return_zero() {
        let dir = std::env::temp_dir().join(format!("cx_test_{}", uuid::Uuid::new_v4()));
        let cx = Chaoxing::new(dir.join("cookies.txt")).unwrap();
        let c = sample_course();
        let cancel = CancellationToken::new();
        assert_eq!(
            increase_chapter_learning_count(&cx, &c, &[], 100, &cancel)
                .await
                .unwrap(),
            0
        );
        assert_eq!(
            increase_chapter_learning_count(&cx, &c, &[sample_point()], 0, &cancel)
                .await
                .unwrap(),
            0
        );
        assert_eq!(
            increase_chapter_learning_count(&cx, &c, &[sample_point()], -3, &cancel)
                .await
                .unwrap(),
            0
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
