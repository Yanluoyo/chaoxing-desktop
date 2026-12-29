use crate::cipher::now_millis;
use crate::client::{Chaoxing, LIVE_REFERER};
use crate::models::{py_str, value_truthy, Course, Job, JobInfo, StudyResult};
use serde_json::{Map, Value};
use tokio_util::sync::CancellationToken;

const DEFAULT_LIVE_DURATION_SECS: f64 = 30.0 * 60.0; // 1800

/// `Live.get_status` URL — exact string interpolation, `jobid` comes from `property._jobid`.
pub fn live_status_url(
    live_id: &str,
    user_id: &str,
    clazz_id: &str,
    knowledge_id: &str,
    course_id: &str,
    property_jobid: &str,
) -> String {
    format!(
        "https://mooc1.chaoxing.com/ananas/live/liveinfo?liveid={live_id}&userid={user_id}&clazzid={clazz_id}&knowledgeid={knowledge_id}&courseid={course_id}&jobid={property_jobid}&ut=s"
    )
}

/// `Live.do_finish` (`saveTimePc`) URL — exact casing and parameter order.
pub fn save_time_url(
    stream_name: &str,
    vdoid: &str,
    user_id: &str,
    timestamp_ms: i64,
    course_id: &str,
) -> String {
    format!(
        "https://zhibo.chaoxing.com/saveTimePc?streamName={stream_name}&vdoid={vdoid}&userId={user_id}&isStart=0&t={timestamp_ms}&courseId={course_id}"
    )
}

/// `total_minutes = (int(adjusted_duration) + 59) // 60` with `adjusted_duration = duration / speed`.
pub fn live_total_minutes(duration_secs: f64, speed: f64) -> i64 {
    let adjusted = duration_secs / speed;
    if !adjusted.is_finite() {
        return 0;
    }
    ((adjusted as i64) + 59).div_euclid(60).max(0)
}

fn property_map(job: &Job) -> Option<&Map<String, Value>> {
    job.property.as_ref().and_then(|p| p.as_object())
}

async fn sleep_cancellable(cancel: &CancellationToken, seconds: f64) -> bool {
    if seconds <= 0.0 {
        return !cancel.is_cancelled();
    }
    let mut remaining = std::time::Duration::from_secs_f64(seconds);
    while remaining > std::time::Duration::ZERO {
        if cancel.is_cancelled() {
            return false;
        }
        let chunk = remaining.min(std::time::Duration::from_secs(1));
        tokio::select! {
            _ = cancel.cancelled() => return false,
            _ = tokio::time::sleep(chunk) => {}
        }
        remaining = remaining.saturating_sub(chunk);
    }
    !cancel.is_cancelled()
}

/// `Live.get_status()` — returns `None` on missing params, HTTP error, invalid JSON, or falsy JSON.
async fn get_live_status(
    cx: &Chaoxing,
    job: &Job,
    user_id: &str,
    clazz_id: &str,
    knowledge_id: &str,
    knowledge_id_truthy: bool,
    course_id: &str,
) -> Option<Value> {
    let prop = property_map(job);
    let live_id_v = prop.and_then(|m| m.get("liveId"));
    let live_id_ok = live_id_v.map(value_truthy).unwrap_or(false);
    if !live_id_ok || user_id.is_empty() || clazz_id.is_empty() || !knowledge_id_truthy {
        log::error!("缺少直播状态查询必要参数");
        return None;
    }
    let live_id = py_str(live_id_v.unwrap());
    let property_jobid = prop
        .and_then(|m| m.get("_jobid"))
        .map(py_str)
        .unwrap_or_default();

    let url = live_status_url(
        &live_id,
        user_id,
        clazz_id,
        knowledge_id,
        course_id,
        &property_jobid,
    );
    match cx.get(&url, &[], &[("Referer", LIVE_REFERER)], 10).await {
        Ok(resp) if resp.ok() => match serde_json::from_str::<Value>(&resp.text) {
            Ok(v) if value_truthy(&v) => Some(v),
            _ => None,
        },
        Ok(resp) => {
            log::error!("获取直播状态失败: HTTP {}", resp.status);
            None
        }
        Err(e) => {
            log::error!("获取直播状态失败: {e}");
            None
        }
    }
}

/// `LiveProcessor.run_live` duration extraction.
/// `None` return models Python's caught exception (intermediate key present but non-dict).
/// Missing/null/0 `duration` defaults to 1800 seconds.
fn extract_live_duration(live_status: &Value) -> Option<f64> {
    let root = live_status.as_object()?;
    let empty = Map::new();

    let temp = match root.get("temp") {
        Some(v) => v.as_object()?,
        None => &empty,
    };
    let data = match temp.get("data") {
        Some(v) => v.as_object()?,
        None => &empty,
    };

    match data.get("duration") {
        Some(v) if value_truthy(v) => match v {
            Value::Number(n) => n.as_f64(),
            Value::String(s) => s.trim().parse::<f64>().ok(),
            _ => None,
        },
        _ => Some(DEFAULT_LIVE_DURATION_SECS),
    }
}

/// `Live.do_finish()` — submits one watch-time tick and checks `body.strip() == "@success"`.
async fn do_finish(cx: &Chaoxing, job: &Job, user_id: &str, course_id: &str) -> bool {
    let prop = property_map(job);
    let stream_name = prop.and_then(|m| m.get("streamName"));
    let vdoid = prop.and_then(|m| m.get("vdoid"));

    if !stream_name.map(value_truthy).unwrap_or(false)
        || !vdoid.map(value_truthy).unwrap_or(false)
        || user_id.is_empty()
    {
        log::error!("缺少直播必要参数，无法提交时长");
        return false;
    }

    let url = save_time_url(
        &py_str(stream_name.unwrap()),
        &py_str(vdoid.unwrap()),
        user_id,
        now_millis(),
        course_id,
    );
    match cx.get(&url, &[], &[("Referer", LIVE_REFERER)], 10).await {
        Ok(resp) => resp.ok() && resp.text.trim() == "@success",
        Err(e) => {
            log::error!("提交直播时长失败: {e}");
            false
        }
    }
}

/// `LiveProcessor.run_live(live, speed)` invoked for `"live"` jobs.
pub async fn study_live(
    cx: &Chaoxing,
    course: &Course,
    job: &Job,
    job_info: &JobInfo,
    speed: f64,
    cancel: &CancellationToken,
) -> StudyResult {
    if cancel.is_cancelled() {
        return StudyResult::Error;
    }
    if !(speed > 0.0) || !speed.is_finite() {
        log::error!("非法的直播倍速: {speed}");
        return StudyResult::Error;
    }

    let user_id = cx.get_uid().unwrap_or_default();
    let knowledge_id = job_info.get_str("knowledgeid");
    let knowledge_id_truthy = value_truthy(&job_info.knowledgeid);

    let live_status = match get_live_status(
        cx,
        job,
        &user_id,
        &course.clazz_id,
        &knowledge_id,
        knowledge_id_truthy,
        &course.course_id,
    )
    .await
    {
        Some(s) => s,
        None => {
            log::error!("直播状态获取失败，无法继续");
            return StudyResult::Error;
        }
    };

    let duration = match extract_live_duration(&live_status) {
        Some(d) => d,
        None => {
            log::error!("解析直播时长失败");
            return StudyResult::Error;
        }
    };

    let total_minutes = live_total_minutes(duration, speed);
    let title = job
        .property
        .as_ref()
        .and_then(|p| p.get("title"))
        .map(py_str)
        .unwrap_or_else(|| if job.name.is_empty() { "未知直播".into() } else { job.name.clone() });
    log::info!(
        "开始刷取直播'{}'，总时长{}分钟（已根据倍速调整）",
        title,
        total_minutes
    );

    for i in 0..total_minutes {
        if cancel.is_cancelled() {
            return StudyResult::Error;
        }
        log::info!("直播'{}'已观看{}/{}分钟", title, i + 1, total_minutes);

        if !do_finish(cx, job, &user_id, &course.course_id).await {
            log::warn!("第{}分钟时长提交失败，将重试", i + 1);
            if !sleep_cancellable(cancel, 5.0).await {
                return StudyResult::Error;
            }
            // Retry once; return value ignored (still counts this iteration).
            let _ = do_finish(cx, job, &user_id, &course.course_id).await;
        }

        // Sleeps after every iteration including the last one: 59 / speed.
        if !sleep_cancellable(cancel, 59.0 / speed).await {
            return StudyResult::Error;
        }
    }

    log::info!("直播'{}'时长刷取完成", title);
    StudyResult::Success
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn live_urls_exact_casing_and_order() {
        let status = live_status_url("L123", "U987", "C555", "K222", "CID1", "prop-job-9");
        assert_eq!(
            status,
            "https://mooc1.chaoxing.com/ananas/live/liveinfo?liveid=L123&userid=U987&clazzid=C555&knowledgeid=K222&courseid=CID1&jobid=prop-job-9&ut=s"
        );
        let save = save_time_url("streamA", "vdoidB", "U987", 1767000000123, "CID1");
        assert_eq!(
            save,
            "https://zhibo.chaoxing.com/saveTimePc?streamName=streamA&vdoid=vdoidB&userId=U987&isStart=0&t=1767000000123&courseId=CID1"
        );
    }

    #[test]
    fn total_minutes_formula_matches_python() {
        // duration 1800, speed 1 -> int(1800)=1800 -> (1800+59)//60 = 30
        assert_eq!(live_total_minutes(1800.0, 1.0), 30);
        // speed 2 -> 900 -> (900+59)//60 = 15
        assert_eq!(live_total_minutes(1800.0, 2.0), 15);
        // non-multiple: 61s -> int(61)=61 -> (61+59)//60 = 2
        assert_eq!(live_total_minutes(61.0, 1.0), 2);
        assert_eq!(live_total_minutes(60.0, 1.0), 1);
        assert_eq!(live_total_minutes(0.0, 1.0), 0);
    }

    #[test]
    fn live_duration_defaults_and_type_errors() {
        // Missing keys -> default 1800
        assert_eq!(extract_live_duration(&json!({})), Some(1800.0));
        assert_eq!(extract_live_duration(&json!({"temp": {}})), Some(1800.0));
        assert_eq!(
            extract_live_duration(&json!({"temp": {"data": {"duration": 0}}})),
            Some(1800.0)
        );
        assert_eq!(
            extract_live_duration(&json!({"temp": {"data": {"duration": null}}})),
            Some(1800.0)
        );
        assert_eq!(
            extract_live_duration(&json!({"temp": {"data": {"duration": 245}}})),
            Some(245.0)
        );
        // Intermediate key present but non-dict -> Python AttributeError -> False/None
        assert_eq!(extract_live_duration(&json!({"temp": null})), None);
        assert_eq!(
            extract_live_duration(&json!({"temp": {"data": 5}})),
            None
        );
    }
}
