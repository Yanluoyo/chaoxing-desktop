use crate::cipher::{md5_hex, now_millis};
use crate::client::{Chaoxing, AUDIO_REFERER, VIDEO_REFERER};
use crate::models::{py_str, value_to_string, value_truthy, Course, Job, JobInfo, StudyResult};
use regex::Regex;
use serde_json::Value;
use std::sync::LazyLock;
use std::time::{Duration, Instant};
use tokio_util::sync::CancellationToken;

static RT_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"-rt_([1d])").unwrap());

/// `Chaoxing.get_enc` — MD5 over the bracketed preimage (no separators).
/// In `study_video` `playingTime` is always an integer number of seconds, so
/// `playing_time_secs * 1000` is formatted as an integer when whole (no `.0`).
pub fn video_enc(
    clazz_id: &str,
    user_id: &str,
    jobid: &str,
    object_id: &str,
    playing_time_secs: f64,
    duration_secs: i64,
) -> String {
    let ms = playing_time_secs * 1000.0;
    let playing_ms = if ms.fract() == 0.0 {
        format!("{}", ms as i64)
    } else {
        format!("{ms}")
    };
    let preimage = format!(
        "[{clazz_id}][{user_id}][{jobid}][{object_id}][{playing_ms}][d_yHJ!$pdA~5][{}][0_{duration_secs}]",
        duration_secs * 1000
    );
    md5_hex(&preimage)
}

/// Equivalent of Python `int(x)` for card/status JSON fields (0 fallback).
fn json_to_i64(v: Option<&Value>) -> i64 {
    match v {
        Some(Value::Number(n)) => n
            .as_i64()
            .or_else(|| n.as_u64().map(|u| u as i64))
            .unwrap_or_else(|| n.as_f64().unwrap_or(0.0) as i64),
        Some(Value::String(s)) => {
            let t = s.trim();
            if let Ok(i) = t.parse::<i64>() {
                i
            } else {
                t.parse::<f64>().unwrap_or(0.0) as i64
            }
        }
        Some(Value::Bool(b)) => {
            if *b {
                1
            } else {
                0
            }
        }
        _ => 0,
    }
}

/// `rt` resolution from card `property.rt` or `-rt_([1d])` inside `otherinfo`.
/// Returns `None` when `rt` stays falsy (caller then tries `[0.9, 1]`).
pub fn resolve_rt(job_rt: Option<&Value>, otherinfo: &str) -> Option<String> {
    if let Some(v) = job_rt {
        if value_truthy(v) {
            return Some(py_str(v));
        }
    }
    if let Some(caps) = RT_RE.captures(otherinfo) {
        if &caps[1] == "d" {
            return Some("0.9".to_string());
        }
        return Some("1".to_string());
    }
    None
}

fn referer_for_kind(kind: &str) -> &'static str {
    if kind == "Video" {
        VIDEO_REFERER
    } else {
        AUDIO_REFERER
    }
}

/// Builds `(url, base_params)` for `video_progress_log`.
/// `base_params` holds the 13 unconditional keys in exact insertion order plus
/// the conditional truthy params; `rt` and `_t` are appended per request attempt.
pub fn build_base_log_params(
    course: &Course,
    job: &Job,
    user_id: &str,
    dtoken: &str,
    duration: i64,
    playing_time: i64,
    kind: &str,
    isdrag: i32,
) -> (String, Vec<(String, String)>) {
    let enc = video_enc(
        &course.clazz_id,
        user_id,
        &job.jobid,
        &job.objectid,
        playing_time as f64,
        duration,
    );
    let mut params: Vec<(String, String)> = vec![
        ("clazzId".into(), course.clazz_id.clone()),
        ("playingTime".into(), playing_time.to_string()),
        ("duration".into(), duration.to_string()),
        ("clipTime".into(), format!("0_{duration}")),
        ("objectId".into(), job.objectid.clone()),
        ("otherInfo".into(), job.otherinfo.clone()),
        ("courseId".into(), course.course_id.clone()),
        ("jobid".into(), job.jobid.clone()),
        ("userid".into(), user_id.to_string()),
        ("isdrag".into(), isdrag.to_string()),
        ("view".into(), "pc".to_string()),
        ("enc".into(), enc),
        ("dtype".into(), kind.to_string()),
    ];
    if !job.video_face_capture_enc.is_empty() {
        params.push((
            "videoFaceCaptureEnc".into(),
            job.video_face_capture_enc.clone(),
        ));
    }
    if let Some(v) = &job.att_duration {
        if value_truthy(v) {
            params.push(("attDuration".into(), py_str(v)));
        }
    }
    if let Some(v) = &job.att_duration_enc {
        if value_truthy(v) {
            params.push(("attDurationEnc".into(), py_str(v)));
        }
    }
    let url = format!(
        "https://mooc1.chaoxing.com/mooc-ans/multimedia/log/a/{}/{}",
        course.cpi, dtoken
    );
    (url, params)
}

fn rand_between(min: f64, max: f64) -> f64 {
    min + rand::random::<f64>() * (max - min)
}

/// Sleeps for `seconds` in <=1s chunks, aborting promptly on cancellation.
/// Returns `true` if the full sleep completed, `false` if cancelled.
pub async fn sleep_cancellable(cancel: &CancellationToken, seconds: f64) -> bool {
    if seconds <= 0.0 {
        return !cancel.is_cancelled();
    }
    let mut remaining = Duration::from_secs_f64(seconds);
    while remaining > Duration::ZERO {
        if cancel.is_cancelled() {
            return false;
        }
        let chunk = remaining.min(Duration::from_secs(1));
        tokio::select! {
            _ = cancel.cancelled() => return false,
            _ = tokio::time::sleep(chunk) => {}
        }
        remaining = remaining.saturating_sub(chunk);
    }
    !cancel.is_cancelled()
}

/// One `perform_request(rt_val)` invocation inside `video_progress_log`.
/// Per spec 3.5, captcha-trigger responses are logged and left as-is (no OCR).
async fn perform_video_log_request(
    cx: &Chaoxing,
    url: &str,
    base_params: &[(String, String)],
    rt_val: &str,
    referer: &str,
) -> (bool, u16) {
    let mut params = base_params.to_vec();
    params.push(("rt".into(), rt_val.to_string()));
    params.push(("_t".into(), now_millis().to_string()));

    let res = match cx.get(url, &params, &[("Referer", referer)], 5).await {
        Ok(r) => r,
        Err(e) => {
            log::error!("视频进度上报请求异常: {e}");
            return (false, 0);
        }
    };

    if res.status == 403 || res.text.contains("验证码") || res.text.contains("validate") {
        log::warn!(
            "检测到验证码拦截 (status={})，当前未启用 OCR 自动通关验证码，保留原始响应",
            res.status
        );
        log::error!("验证码通关失败/未启用，可能需要手动干预 (job url={url})");
    }

    if res.status == 200 {
        match res.json() {
            Ok(v) => {
                let passed = v
                    .get("isPassed")
                    .and_then(|b| b.as_bool())
                    .unwrap_or(false);
                (passed, 200)
            }
            Err(e) => {
                log::error!("视频进度响应解析 JSON 失败: {e}");
                (false, 200)
            }
        }
    } else {
        if res.status != 403 {
            log::error!("未知错误: {}", res.status);
        } else {
            log::debug!("视频进度上报返回403: {}", url);
        }
        (false, res.status)
    }
}

/// `Chaoxing.video_progress_log` -> `(passed, status_code)`.
#[allow(clippy::too_many_arguments)]
async fn video_progress_log(
    cx: &Chaoxing,
    course: &Course,
    job: &Job,
    dtoken: &str,
    duration: i64,
    playing_time: i64,
    kind: &str,
    isdrag: i32,
    referer: &str,
) -> (bool, u16) {
    cx.limit_video_log(2.0, 2.0).await;

    if job.otherinfo.contains("courseId") {
        log::error!("unexpected otherinfo containing courseId: {}", job.otherinfo);
        return (false, 0);
    }

    let user_id = match cx.get_uid() {
        Ok(u) => u,
        Err(e) => {
            log::error!("获取 userid 失败: {e}");
            return (false, 0);
        }
    };

    let (url, base_params) = build_base_log_params(
        course,
        job,
        &user_id,
        dtoken,
        duration,
        playing_time,
        kind,
        isdrag,
    );

    if let Some(rt_val) = resolve_rt(job.rt.as_ref(), &job.otherinfo) {
        return perform_video_log_request(cx, &url, &base_params, &rt_val, referer).await;
    }

    log::warn!("Failed to get rt, 尝试 rt = 0.9 / 1");
    for rt_candidate in ["0.9", "1"] {
        let (passed, status) =
            perform_video_log_request(cx, &url, &base_params, rt_candidate, referer).await;
        if status == 200 {
            return (passed, 200);
        } else if status == 403 {
            log::warn!("出现403报错, 正常尝试切换rt");
            continue;
        } else {
            break;
        }
    }
    (false, 403)
}

/// `Chaoxing._refresh_video_status`
async fn refresh_video_status(
    cx: &Chaoxing,
    job: &Job,
    referer: &str,
) -> Option<Value> {
    cx.limit_rate(0.5, 0.2).await;
    let url = format!(
        "https://mooc1.chaoxing.com/ananas/status/{}?k={}&flag=normal",
        job.objectid,
        cx.get_fid()
    );
    let resp = match cx.get(&url, &[], &[("Referer", referer)], 8).await {
        Ok(r) => r,
        Err(e) => {
            log::debug!("刷新视频状态失败: {e}");
            return None;
        }
    };
    if resp.status != 200 {
        log::debug!("刷新视频状态返回码异常: {}", resp.status);
        return None;
    }
    let data = match resp.json() {
        Ok(d) => d,
        Err(e) => {
            log::debug!("解析视频状态响应失败: {e}");
            return None;
        }
    };
    if data.get("status").and_then(|s| s.as_str()) == Some("success") {
        Some(data)
    } else {
        None
    }
}

/// `Chaoxing._recover_after_forbidden`
async fn recover_after_forbidden(
    cx: &Chaoxing,
    job: &Job,
    referer: &str,
) -> Option<Value> {
    cx.load_cookies_from_file();
    let refreshed = refresh_video_status(cx, job, referer).await;
    if refreshed.is_some() {
        return refreshed;
    }
    if cx.relogin_if_needed().await {
        return refresh_video_status(cx, job, referer).await;
    }
    None
}

/// `Chaoxing.study_video` — `_type` (`kind`) is `"Video"` or `"Audio"`.
pub async fn study_video(
    cx: &Chaoxing,
    course: &Course,
    job: &Job,
    _job_info: &JobInfo,
    speed: f64,
    kind: &str,
    cancel: &CancellationToken,
) -> StudyResult {
    if cancel.is_cancelled() {
        return StudyResult::Error;
    }
    let referer = referer_for_kind(kind);

    // Initial status metadata (default session timeout = 5s).
    let info_url = format!(
        "https://mooc1.chaoxing.com/ananas/status/{}?k={}&flag=normal",
        job.objectid,
        cx.get_fid()
    );
    let info_resp = match cx.get(&info_url, &[], &[("Referer", referer)], 5).await {
        Ok(r) => r,
        Err(e) => {
            log::error!("获取视频状态失败: {e}");
            return StudyResult::Error;
        }
    };
    let video_info: Value = match info_resp.json() {
        Ok(v) => v,
        Err(e) => {
            log::error!("视频状态响应非有效 JSON: {e}");
            return StudyResult::Error;
        }
    };
    if video_info.get("status").and_then(|v| v.as_str()) != Some("success") {
        log::error!("Unknown video status: {}", value_to_string(&video_info["status"]));
        return StudyResult::Error;
    }

    let mut dtoken = value_to_string(&video_info["dtoken"]);
    let mut duration: i64 = json_to_i64(video_info.get("duration"));
    // Card playTime is milliseconds: int(playTime) // 1000 (not used from status JSON).
    let mut play_time: f64 = json_to_i64(job.play_time.as_ref()).div_euclid(1000) as f64;
    let mut last_log_time: f64 = 0.0;
    let mut last_iter = Instant::now();
    let mut wait_time: f64 = (rand_between(30.0, 90.0) as i64) as f64;

    let mut forbidden_retry = 0u32;
    const MAX_FORBIDDEN_RETRY: u32 = 2;

    log::info!(
        "开始任务: {}, 总时长: {}s, 已进行: {}s",
        job.name,
        duration,
        play_time
    );

    // Step A — instant-completion probe ("秒过"), isdrag = 4, playingTime = duration.
    let (mut passed, _state) =
        video_progress_log(cx, course, job, &dtoken, duration, duration, kind, 4, referer).await;
    if passed {
        log::info!("任务瞬间完成: {}", job.name);
        return StudyResult::Success;
    }
    if cancel.is_cancelled() {
        return StudyResult::Error;
    }

    // Step B — main loop.
    while !passed {
        if cancel.is_cancelled() {
            log::info!("视频任务已取消: {}", job.name);
            return StudyResult::Error;
        }

        if (play_time - last_log_time) >= wait_time || play_time == duration as f64 {
            let (p, state) = video_progress_log(
                cx,
                course,
                job,
                &dtoken,
                duration,
                play_time as i64,
                kind,
                3,
                referer,
            )
            .await;
            passed = p;

            if state == 403 {
                if forbidden_retry >= MAX_FORBIDDEN_RETRY {
                    log::warn!("403重试失败, 跳过当前任务");
                    return StudyResult::Forbidden;
                }
                forbidden_retry += 1;
                log::warn!("出现403报错, 正在尝试刷新会话状态 (第{}次)", forbidden_retry);

                if !sleep_cancellable(cancel, rand_between(2.0, 4.0)).await {
                    return StudyResult::Error;
                }

                match recover_after_forbidden(cx, job, referer).await {
                    Some(meta)
                        if value_truthy(meta.get("dtoken").unwrap_or(&Value::Null))
                            && meta.get("duration").map_or(false, |v| !v.is_null()) =>
                    {
                        dtoken = value_to_string(&meta["dtoken"]);
                        duration = json_to_i64(meta.get("duration"));
                        if let Some(pt) = meta.get("playTime") {
                            if !pt.is_null() {
                                // QUIRK: NOT divided by 1000 here (matches Python).
                                play_time = json_to_i64(Some(pt)) as f64;
                            }
                        }
                        log::debug!("刷新后的令牌: {}, 持续时间: {}, 播放时间: {}", dtoken, duration, play_time);
                        // Skips wait_time/last_log_time update, dt advance, last_iter update, and 1s sleep.
                        continue;
                    }
                    _ => {
                        log::error!("会话恢复失败，刷新后的元数据缺少必要字段 (dtoken, duration)");
                        return StudyResult::Error;
                    }
                }
            } else if !passed && state != 200 {
                return StudyResult::Error;
            }

            wait_time = (rand_between(30.0, 90.0) as i64) as f64;
            last_log_time = play_time;
        }

        let now = Instant::now();
        let dt = now.duration_since(last_iter).as_secs_f64() * speed;
        last_iter = now;
        play_time = (play_time + dt).min(duration as f64);

        // gc.THRESHOLD == 1s real time (not divided by speed).
        if !sleep_cancellable(cancel, 1.0).await {
            return StudyResult::Error;
        }
    }

    log::info!("任务完成: {}", job.name);
    StudyResult::Success
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn sample_course() -> Course {
        Course {
            id: "1".into(),
            info: "".into(),
            roleid: "0".into(),
            clazz_id: "12345678".into(),
            course_id: "55667788".into(),
            cpi: "427736946".into(),
            title: "测试课程".into(),
            desc: "".into(),
            teacher: "".into(),
        }
    }

    #[test]
    fn video_enc_matches_spec_vector_and_integer_ms() {
        assert_eq!(
            video_enc("12345678", "987654321", "7654321", "a1b2c3d4e5", 120.0, 600),
            "9f021cf57c0fd5c990acc90f442cf4f6"
        );
        // Whole f64 playing time must not emit `.0` in `[playing*1000]`.
        assert_eq!(
            video_enc("12345678", "987654321", "7654321", "a1b2c3d4e5", 600.0, 600),
            md5_hex("[12345678][987654321][7654321][a1b2c3d4e5][600000][d_yHJ!$pdA~5][600000][0_600]")
        );
    }

    #[test]
    fn resolve_rt_priority_and_regex() {
        assert_eq!(resolve_rt(Some(&json!("0.8")), "x-rt_d"), Some("0.8".into()));
        assert_eq!(resolve_rt(Some(&json!("")), "abc-rt_def"), Some("0.9".into()));
        assert_eq!(resolve_rt(None, "abc-rt_1-def"), Some("1".into()));
        assert_eq!(resolve_rt(Some(&json!(0)), "abc-rt_1-def"), Some("1".into()));
        assert_eq!(resolve_rt(Some(&json!(0.9)), ""), Some("0.9".into()));
        assert_eq!(resolve_rt(None, "nodeId_123-cpi_456"), None);
        // Only 1 and d are matched by -rt_([1d]).
        assert_eq!(resolve_rt(None, "-rt_2"), None);
    }

    #[test]
    fn base_log_params_exact_keys_order_and_conditionals() {
        let course = sample_course();
        let mut job = Job {
            kind: "video".into(),
            jobid: "job-1".into(),
            objectid: "obj-1".into(),
            otherinfo: "nodeId_1-cpi_2".into(),
            ..Default::default()
        };

        let (url, params) =
            build_base_log_params(&course, &job, "987654321", "tok123", 600, 120, "Video", 4);
        assert_eq!(
            url,
            "https://mooc1.chaoxing.com/mooc-ans/multimedia/log/a/427736946/tok123"
        );
        let keys: Vec<&str> = params.iter().map(|(k, _)| k.as_str()).collect();
        assert_eq!(
            keys,
            vec![
                "clazzId",
                "playingTime",
                "duration",
                "clipTime",
                "objectId",
                "otherInfo",
                "courseId",
                "jobid",
                "userid",
                "isdrag",
                "view",
                "enc",
                "dtype"
            ]
        );
        assert_eq!(params[1].1, "120");
        assert_eq!(params[2].1, "600");
        assert_eq!(params[3].1, "0_600");
        assert_eq!(params[9].1, "4");
        assert_eq!(params[10].1, "pc");
        assert_eq!(
            params[11].1,
            video_enc("12345678", "987654321", "job-1", "obj-1", 120.0, 600)
        );
        assert_eq!(params[12].1, "Video");

        // Truthy conditionals appended in exact order; empty/zero omitted.
        job.video_face_capture_enc = "faceEnc".into();
        job.att_duration = Some(json!("30"));
        job.att_duration_enc = Some(json!(0)); // 0 is falsy -> omitted
        let (_, params2) =
            build_base_log_params(&course, &job, "987654321", "tok123", 600, 600, "Audio", 3);
        let keys2: Vec<&str> = params2.iter().map(|(k, _)| k.as_str()).collect();
        assert_eq!(
            &keys2[13..],
            &["videoFaceCaptureEnc", "attDuration"][..]
        );
        assert_eq!(params2[12].1, "Audio");
        assert_eq!(params2[13].0, "videoFaceCaptureEnc");
        assert_eq!(params2[13].1, "faceEnc");
        assert_eq!(params2[14].0, "attDuration");
        assert_eq!(params2[14].1, "30");
        assert_eq!(params2.len(), 15);
        assert_eq!(params2[9].1, "3");
    }
}
