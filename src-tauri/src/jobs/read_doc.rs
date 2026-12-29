use crate::cipher::now_millis;
use crate::client::Chaoxing;
use crate::models::{value_to_string, Course, Job, JobInfo, StudyResult};
use regex::Regex;
use std::sync::LazyLock;

static NODE_ID_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"nodeId_(.*?)-").unwrap());

/// Extracts the first capture of `nodeId_(.*?)-` from card `otherinfo`.
pub fn extract_knowledge_id(otherinfo: &str) -> Option<String> {
    NODE_ID_RE
        .captures(otherinfo)
        .and_then(|caps| caps.get(1))
        .map(|m| m.as_str().to_string())
}

/// Exact ordered query params for `study_read` (`GET /ananas/job/readv2`).
pub fn read_query_params(
    course: &Course,
    job: &Job,
    job_info: &JobInfo,
) -> Vec<(String, String)> {
    vec![
        ("jobid".into(), job.jobid.clone()),
        ("knowledgeid".into(), job_info.get_str("knowledgeid")),
        ("jtoken".into(), job.jtoken.clone()),
        ("courseid".into(), course.course_id.clone()),
        ("clazzid".into(), course.clazz_id.clone()),
    ]
}

/// Raw f-string concatenated URL for `study_document` (no URL-encoding, no `params=` dict).
pub fn document_url(
    course: &Course,
    job: &Job,
    knowledge_id: &str,
    timestamp_ms: i64,
) -> String {
    format!(
        "https://mooc1.chaoxing.com/ananas/job/document?jobid={}&knowledgeid={}&courseid={}&clazzid={}&jtoken={}&_dc={}",
        job.jobid, knowledge_id, course.course_id, course.clazz_id, job.jtoken, timestamp_ms
    )
}

/// `Chaoxing.study_read` — 阅读任务学习, 仅完成任务点, 并不增长时长.
pub async fn study_read(
    cx: &Chaoxing,
    course: &Course,
    job: &Job,
    job_info: &JobInfo,
) -> StudyResult {
    let params = read_query_params(course, job, job_info);
    match cx
        .get(
            "https://mooc1.chaoxing.com/ananas/job/readv2",
            &params,
            &[],
            5,
        )
        .await
    {
        Ok(resp) if resp.status == 200 => match resp.json() {
            Ok(v) => {
                let msg = v.get("msg").map(value_to_string).unwrap_or_default();
                log::info!("阅读任务学习 -> {msg}");
                // Spec 4.1: returns SUCCESS unconditionally on HTTP 200 + parsed JSON.
                StudyResult::Success
            }
            Err(e) => {
                log::error!("阅读任务响应 JSON 解析失败: {e}");
                StudyResult::Error
            }
        },
        Ok(resp) => {
            log::error!("阅读任务学习失败 -> [{}]{}", resp.status, resp.text);
            StudyResult::Error
        }
        Err(e) => {
            log::error!("阅读任务请求异常: {e}");
            StudyResult::Error
        }
    }
}

/// `Chaoxing.study_document`
pub async fn study_document(
    cx: &Chaoxing,
    course: &Course,
    job: &Job,
) -> StudyResult {
    let knowledge_id = match extract_knowledge_id(&job.otherinfo) {
        Some(k) => k,
        None => {
            log::error!(
                "document 任务 otherinfo 缺少 nodeId_(.*?)- 匹配: {}",
                job.otherinfo
            );
            return StudyResult::Error;
        }
    };
    let url = document_url(course, job, &knowledge_id, now_millis());
    match cx.get(&url, &[], &[], 5).await {
        Ok(resp) if resp.status == 200 => StudyResult::Success,
        Ok(resp) => {
            log::error!("文档任务学习失败 [{}]: {}", resp.status, resp.text);
            StudyResult::Error
        }
        Err(e) => {
            log::error!("文档任务请求异常: {e}");
            StudyResult::Error
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_non_greedy_node_id() {
        assert_eq!(
            extract_knowledge_id("nodeId_1041511324-cpi_427736946").as_deref(),
            Some("1041511324")
        );
        assert_eq!(
            extract_knowledge_id("a&nodeId_11-x&nodeId_22-y").as_deref(),
            Some("11")
        );
        assert_eq!(extract_knowledge_id("nodeId_123").as_deref(), None);
        assert_eq!(extract_knowledge_id("no match").as_deref(), None);
    }

    #[test]
    fn document_url_exact_format() {
        let course = Course {
            id: "1".into(),
            info: "".into(),
            roleid: "0".into(),
            clazz_id: "888".into(),
            course_id: "999".into(),
            cpi: "123".into(),
            title: "".into(),
            desc: "".into(),
            teacher: "".into(),
        };
        let job = Job {
            kind: "document".into(),
            jobid: "job123".into(),
            jtoken: "tok-abc".into(),
            otherinfo: "nodeId_1041511324-cpi_427736946".into(),
            ..Default::default()
        };
        let url = document_url(&course, &job, "1041511324", 1767000000123);
        assert_eq!(
            url,
            "https://mooc1.chaoxing.com/ananas/job/document?jobid=job123&knowledgeid=1041511324&courseid=999&clazzid=888&jtoken=tok-abc&_dc=1767000000123"
        );
    }

    #[test]
    fn read_params_use_job_info_knowledgeid_and_lowercase_courseid_clazzid() {
        let course = Course {
            id: "1".into(),
            info: "".into(),
            roleid: "0".into(),
            clazz_id: "888".into(),
            course_id: "999".into(),
            cpi: "123".into(),
            title: "".into(),
            desc: "".into(),
            teacher: "".into(),
        };
        let job = Job {
            jobid: "rjob".into(),
            jtoken: "rtok".into(),
            otherinfo: "nodeId_777-x".into(),
            ..Default::default()
        };
        let mut job_info = JobInfo::default();
        job_info.knowledgeid = serde_json::json!("555");
        let params = read_query_params(&course, &job, &job_info);
        assert_eq!(
            params,
            vec![
                ("jobid".to_string(), "rjob".to_string()),
                ("knowledgeid".to_string(), "555".to_string()),
                ("jtoken".to_string(), "rtok".to_string()),
                ("courseid".to_string(), "999".to_string()),
                ("clazzid".to_string(), "888".to_string()),
            ]
        );
    }
}
