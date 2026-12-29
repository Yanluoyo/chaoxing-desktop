use std::collections::HashSet;

use regex::Regex;
use scraper::{ElementRef, Html, Selector};
use serde_json::{json, Value};

use crate::client::Chaoxing;
use crate::models::{
    value_to_string, value_truthy, Course, CoursePoint, Job, JobInfo, Point, StudyResult,
};

const COURSELIST_URL: &str = "https://mooc2-ans.chaoxing.com/mooc2-ans/visit/courselistdata";
const INTERACTION_URL: &str = "https://mooc2-ans.chaoxing.com/mooc2-ans/visit/interaction";
const ROOT_REFERER: &str = "https://mooc2-ans.chaoxing.com/mooc2-ans/visit/interaction?moocDomain=https://mooc1-1.chaoxing.com/mooc-ans";
const CARDS_URL: &str = "https://mooc1.chaoxing.com/mooc-ans/knowledge/cards";
const EMPTYPAGE_URL: &str = "https://mooc1.chaoxing.com/mooc-ans/mycourse/studentstudyAjax";

fn selector(css: &str) -> Selector {
    Selector::parse(css).expect("valid static CSS selector")
}

fn attr_or_empty(el: &ElementRef<'_>, name: &str) -> String {
    el.attr(name).unwrap_or("").to_string()
}

fn first_descendant_attr(el: ElementRef<'_>, css: &str, attr: &str) -> Option<String> {
    el.select(&selector(css))
        .next()
        .and_then(|e| e.attr(attr))
        .map(str::to_string)
}

fn val_or(obj: &Value, key: &str, default: Value) -> Value {
    obj.get(key).cloned().unwrap_or(default)
}

fn str_or(obj: &Value, key: &str) -> String {
    obj.get(key).map(value_to_string).unwrap_or_default()
}

fn str_lower_field(obj: &Value, key: &str) -> String {
    obj.get(key)
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_lowercase()
}

/// Parse course cards (`div.course`) from the root/folder course list HTML.
pub fn decode_course_list(html: &str) -> Vec<Course> {
    let doc = Html::parse_document(html);
    let course_sel = selector("div.course");
    let not_open_a_sel = selector("a.not-open-tip");
    let not_open_div_sel = selector("div.not-open-tip");
    let cpi_re = Regex::new(r"cpi=([^&]*)").expect("valid cpi regex");

    let mut courses = Vec::new();
    for course in doc.select(&course_sel) {
        if course.select(&not_open_a_sel).next().is_some()
            || course.select(&not_open_div_sel).next().is_some()
        {
            continue;
        }

        let href = first_descendant_attr(course, "a", "href").unwrap_or_default();
        let cpi = cpi_re
            .captures(&href)
            .and_then(|c| c.get(1))
            .map(|m| m.as_str().to_string())
            .unwrap_or_default();

        let title = first_descendant_attr(course, "span.course-name", "title").unwrap_or_default();
        let desc = first_descendant_attr(course, "p.margint10", "title").unwrap_or_default();
        let teacher = first_descendant_attr(course, "p.color3", "title").unwrap_or_default();

        courses.push(Course {
            id: attr_or_empty(&course, "id"),
            info: attr_or_empty(&course, "info"),
            roleid: attr_or_empty(&course, "roleid"),
            clazz_id: first_descendant_attr(course, "input.clazzId", "value").unwrap_or_default(),
            course_id: first_descendant_attr(course, "input.courseId", "value").unwrap_or_default(),
            cpi,
            title,
            desc,
            teacher,
        });
    }
    courses
}

/// Parse folder `<li>` items under `ul.file-list`, returning `(fileid, rename_value)`.
pub fn decode_course_folder(html: &str) -> Vec<(String, String)> {
    let doc = Html::parse_document(html);
    let li_sel = selector("ul.file-list > li");
    let rename_sel = selector("input.rename-input");

    let mut folders = Vec::new();
    for li in doc.select(&li_sel) {
        let fileid = match li.attr("fileid") {
            Some(v) if !v.is_empty() => v.to_string(),
            _ => continue,
        };
        let rename = li
            .select(&rename_sel)
            .next()
            .and_then(|e| e.attr("value"))
            .unwrap_or("")
            .to_string();
        folders.push((fileid, rename));
    }
    folders
}

/// Parse chapter points (`div.chapter_unit` -> descendant `li`).
pub fn decode_course_point(html: &str) -> CoursePoint {
    let doc = Html::parse_document(html);
    let unit_sel = selector("div.chapter_unit");
    let li_sel = selector("li");
    let div_sel = selector("div");
    let click_sel = selector("a.clicktitle");
    let job_count_sel = selector("input.knowledgeJobCount");
    let tips_sel = selector("span.bntHoverTips");
    let cur_id_re = Regex::new(r"^cur(\d{1,20})$").expect("valid cur id regex");

    let mut has_locked = false;
    let mut points = Vec::new();

    for unit in doc.select(&unit_sel) {
        for li in unit.select(&li_sel) {
            let point_el = li.select(&div_sel).find(|d| {
                d.attr("id")
                    .map(|id| cur_id_re.is_match(id))
                    .unwrap_or(false)
            });
            let Some(point_el) = point_el else {
                continue;
            };
            let raw_id = point_el.attr("id").unwrap_or("");
            let point_id = match cur_id_re.captures(raw_id) {
                Some(caps) => caps
                    .get(1)
                    .map(|m| m.as_str().to_string())
                    .unwrap_or_default(),
                None => continue,
            };

            let title = point_el
                .select(&click_sel)
                .next()
                .map(|a| a.text().collect::<String>().replace('\n', "").trim().to_string())
                .unwrap_or_default();

            let job_count_input = point_el.select(&job_count_sel).next();
            let tips_el = point_el.select(&tips_sel).next();
            let tips_text = tips_el.map(|t| t.text().collect::<String>()).unwrap_or_default();

            let (job_count, need_unlock) = match job_count_input {
                Some(input) => (json!(input.attr("value").unwrap_or("")), false),
                None => {
                    let need = tips_el.is_some() && tips_text.contains("解锁");
                    (json!(1), need)
                }
            };
            let has_finished = tips_el.is_some() && tips_text.contains("已完成");

            if need_unlock {
                has_locked = true;
            }

            points.push(Point {
                id: point_id,
                title,
                job_count,
                has_finished,
                need_unlock,
            });
        }
    }

    CoursePoint { has_locked, points }
}

fn extract_job_info(cards_data: &Value) -> Option<JobInfo> {
    let defaults = cards_data.get("defaults")?;
    if !value_truthy(defaults) {
        return None;
    }
    Some(JobInfo {
        ktoken: val_or(defaults, "ktoken", json!("")),
        mtEnc: val_or(defaults, "mtEnc", json!("")),
        reportTimeInterval: val_or(defaults, "reportTimeInterval", json!(60)),
        defenc: val_or(defaults, "defenc", json!("")),
        cardid: val_or(defaults, "cardid", json!("")),
        cpi: val_or(defaults, "cpi", json!("")),
        qnenc: val_or(defaults, "qnenc", json!("")),
        knowledgeid: val_or(defaults, "knowledgeid", json!("")),
    })
}

fn process_work_task(card: &Value, otherinfo: &str) -> Job {
    let prop = card.get("property");
    let prop_jobid = prop.and_then(|p| p.get("_jobid"));
    let prop_workid = prop.and_then(|p| p.get("workid"));
    let jobid = [card.get("jobid"), prop_jobid, prop_workid]
        .into_iter()
        .flatten()
        .find(|v| value_truthy(v))
        .map(value_to_string)
        .unwrap_or_default();

    Job {
        kind: "workid".to_string(),
        jobid,
        otherinfo: otherinfo.to_string(),
        mid: val_or(card, "mid", json!("")),
        enc: str_or(card, "enc"),
        aid: val_or(card, "aid", json!("")),
        ..Job::default()
    }
}

fn process_read_task(card: &Value) -> Option<Job> {
    let is_read = card.get("type").and_then(Value::as_str) == Some("read");
    let already_read = card
        .get("property")
        .and_then(|p| p.get("read"))
        .map(value_truthy)
        .unwrap_or(false);
    if !(is_read && !already_read) {
        return None;
    }

    let empty_prop = Value::Object(serde_json::Map::new());
    let prop = card.get("property").unwrap_or(&empty_prop);
    Some(Job {
        kind: "read".to_string(),
        title: str_or(prop, "title"),
        id: str_or(prop, "id"),
        jobid: str_or(card, "jobid"),
        jtoken: str_or(card, "jtoken"),
        mid: val_or(card, "mid", json!("")),
        otherinfo: str_or(card, "otherInfo"),
        enc: str_or(card, "enc"),
        aid: val_or(card, "aid", json!("")),
        ..Job::default()
    })
}

fn process_video_task(card: &Value, prop: &Value, otherinfo: &str) -> Option<Job> {
    // Python `card["mid"]` only raises KeyError when the key is absent; JSON null is kept as None.
    let mid = card.get("mid")?.clone();
    Some(Job {
        kind: "video".to_string(),
        jobid: str_or(card, "jobid"),
        name: str_or(prop, "name"),
        otherinfo: otherinfo.to_string(),
        mid,
        objectid: str_or(card, "objectId"),
        aid: val_or(card, "aid", json!("")),
        play_time: Some(val_or(card, "playTime", json!(0))),
        rt: Some(val_or(prop, "rt", json!(""))),
        att_duration: Some(val_or(card, "attDuration", json!(""))),
        att_duration_enc: Some(val_or(card, "attDurationEnc", json!(""))),
        video_face_capture_enc: str_or(card, "videoFaceCaptureEnc"),
        ..Job::default()
    })
}

fn process_document_task(card: &Value, prop: &Value, otherinfo: &str) -> Job {
    Job {
        kind: "document".to_string(),
        jobid: str_or(card, "jobid"),
        otherinfo: otherinfo.to_string(),
        jtoken: str_or(card, "jtoken"),
        mid: val_or(card, "mid", json!("")),
        enc: str_or(card, "enc"),
        aid: val_or(card, "aid", json!("")),
        objectid: str_or(prop, "objectid"),
        ..Job::default()
    }
}

fn process_live_task(card: &Value, prop: &Value, otherinfo: &str) -> Job {
    let jobid = match card.get("jobid") {
        Some(v) => value_to_string(v),
        None => card
            .get("id")
            .map(crate::models::py_str)
            .unwrap_or_default(),
    };
    let name = match prop.get("title") {
        Some(v) => value_to_string(v),
        None => match prop.get("name") {
            Some(v) => value_to_string(v),
            None => "未知直播".to_string(),
        },
    };

    Job {
        kind: "live".to_string(),
        jobid,
        name,
        otherinfo: otherinfo.to_string(),
        mid: val_or(card, "mid", json!("")),
        objectid: str_or(card, "objectId"),
        aid: val_or(card, "aid", json!("")),
        live_id: Some(prop.get("liveId").cloned().unwrap_or(Value::Null)),
        stream_name: Some(prop.get("streamName").cloned().unwrap_or(Value::Null)),
        property: Some(card.get("property").cloned().unwrap_or(json!({}))),
        ..Job::default()
    }
}

fn process_attachment_cards(cards_data: &Value) -> Vec<Job> {
    let mut job_list = Vec::new();
    let Some(cards) = cards_data.get("attachments").and_then(Value::as_array) else {
        return job_list;
    };

    for card in cards {
        let is_passed = card.get("isPassed").map(value_truthy).unwrap_or(false);
        if is_passed {
            continue;
        }

        let job_is_null = card.get("job").map(Value::is_null).unwrap_or(true);
        if job_is_null {
            // No `otherInfo` truncation in this branch (matches Python early `continue`).
            if str_lower_field(card, "type") == "workid" {
                job_list.push(process_work_task(card, &str_or(card, "otherInfo")));
                continue;
            }
            if let Some(read_job) = process_read_task(card) {
                job_list.push(read_job);
            }
            continue;
        }

        let raw_otherinfo = str_or(card, "otherInfo");
        let otherinfo = raw_otherinfo
            .split_once('&')
            .map(|(prefix, _)| prefix)
            .unwrap_or(&raw_otherinfo);

        let card_type = str_lower_field(card, "type");
        let empty_prop = Value::Object(serde_json::Map::new());
        let prop = card.get("property").unwrap_or(&empty_prop);
        let prop_type = str_lower_field(prop, "type");
        let resource_type = str_lower_field(prop, "resourceType");

        let non_null_key = |key: &str| prop.get(key).map(|v| !v.is_null()).unwrap_or(false);
        let is_live = card_type.contains("live")
            || prop_type.contains("live")
            || resource_type.contains("live")
            || card_type.contains("livestream")
            || non_null_key("liveId")
            || non_null_key("streamName")
            || non_null_key("vdoid");

        if is_live {
            job_list.push(process_live_task(card, prop, otherinfo));
        } else if card_type == "video" {
            if let Some(v) = process_video_task(card, prop, otherinfo) {
                job_list.push(v);
            }
        } else if card_type == "document" {
            job_list.push(process_document_task(card, prop, otherinfo));
        } else if card_type == "workid" {
            job_list.push(process_work_task(card, otherinfo));
        } else {
            log::warn!("Unknown card type: {}", card_type);
        }
    }

    job_list
}

/// Parse `mArg` cards HTML -> `(jobs, job_info, notOpen)`.
pub fn decode_course_card(html: &str) -> (Vec<Job>, Option<JobInfo>, bool) {
    if html.contains("章节未开放") {
        return (vec![], None, true);
    }

    // Strip ONLY ASCII spaces from the entire HTML; regex is NOT dotall.
    let stripped = html.replace(' ', "");
    let marg_re = Regex::new(r"mArg=\{(.*?)\};").expect("valid mArg regex");
    let Some(caps) = marg_re.captures(&stripped) else {
        return (vec![], None, false);
    };
    let wrapped = format!("{{{}}}", &caps[1]);
    let Ok(cards_data) = serde_json::from_str::<Value>(&wrapped) else {
        return (vec![], None, false);
    };
    if !value_truthy(&cards_data) {
        return (vec![], None, false);
    }

    let job_info = extract_job_info(&cards_data);
    let job_list = process_attachment_cards(&cards_data);
    (job_list, job_info, false)
}

fn dedupe_courses<'a>(courses: impl Iterator<Item = &'a Course>) -> Vec<Course> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for course in courses {
        if seen.insert(course.key()) {
            out.push(course.clone());
        }
    }
    out
}

fn format_course_list(all: &[Course]) -> String {
    all.iter()
        .map(|c| format!("  ID: {} 班级ID: {} 课程名: {}", c.course_id, c.clazz_id, c.title))
        .collect::<Vec<_>>()
        .join("\n")
}

/// Filter and deduplicate courses per `main.py` rules (GUI supplies `course_list` directly).
pub fn filter_courses(all: &[Course], course_list: &[String]) -> Result<Vec<Course>, String> {
    let normalized: Vec<String> = course_list
        .iter()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();

    if normalized.is_empty() {
        return Err(format!(
            "未指定要学习的课程。请填写课程ID, 或使用 course_list = all 学习全部课程。\n{}",
            format_course_list(all)
        ));
    }

    if normalized.iter().any(|item| item == "all" || item == "*") {
        if normalized.len() > 1 {
            return Err(format!(
                "all / * 表示全部课程, 不能和课程ID混写: {}",
                normalized.join(", ")
            ));
        }
        return Ok(dedupe_courses(all.iter()));
    }

    let wanted: HashSet<&str> = normalized.iter().map(String::as_str).collect();
    let course_task = dedupe_courses(
        all.iter()
            .filter(|c| wanted.contains(c.course_id.as_str())),
    );

    let matched: HashSet<&str> = course_task.iter().map(|c| c.course_id.as_str()).collect();
    let unmatched: Vec<&str> = normalized
        .iter()
        .map(String::as_str)
        .filter(|item| !matched.contains(item))
        .collect();

    if !unmatched.is_empty() {
        return Err(format!(
            "课程ID {} 不在当前账号的课程列表中（course_list 只接受 courseId, 课程名无效）, 本次未启动任何刷课任务。可用课程如下:\n{}",
            unmatched.join(", "),
            format_course_list(all)
        ));
    }

    Ok(course_task)
}

impl Chaoxing {
    pub async fn get_course_list(&self) -> anyhow::Result<Vec<Course>> {
        let root_form = crate::client::kv(&[
            ("courseType", "1"),
            ("courseFolderId", "0"),
            ("query", ""),
            ("superstarClass", "0"),
        ]);
        let root_resp = self
            .post_form(
                COURSELIST_URL,
                &[],
                &root_form,
                &[("Referer", ROOT_REFERER)],
                5,
            )
            .await?;
        let mut course_list = decode_course_list(&root_resp.text);

        let interaction_resp = self.get(INTERACTION_URL, &[], &[], 5).await?;
        let folders = decode_course_folder(&interaction_resp.text);

        for (folder_id, _rename) in folders {
            let form = vec![
                ("courseType".to_string(), "1".to_string()),
                ("courseFolderId".to_string(), folder_id),
                ("query".to_string(), String::new()),
                ("superstarClass".to_string(), "0".to_string()),
            ];
            let resp = self.post_form(COURSELIST_URL, &[], &form, &[], 5).await?;
            course_list.extend(decode_course_list(&resp.text));
        }

        Ok(course_list)
    }

    pub async fn get_course_point(&self, course: &Course) -> anyhow::Result<CoursePoint> {
        let url = format!(
            "https://mooc2-ans.chaoxing.com/mooc2-ans/mycourse/studentcourse?courseid={}&clazzid={}&cpi={}&ut=s",
            course.course_id, course.clazz_id, course.cpi
        );
        let resp = self.get(&url, &[], &[], 5).await?;
        Ok(decode_course_point(&resp.text))
    }

    pub async fn get_job_list(
        &self,
        course: &Course,
        point: &Point,
    ) -> (Vec<Job>, JobInfo, bool) {
        self.limit_rate(0.5, 0.0).await;

        let mut job_list = Vec::new();
        let mut merged_info = JobInfo::default();

        for num in ["0", "1", "2", "3", "4", "5", "6"] {
            let query = vec![
                ("clazzid".to_string(), course.clazz_id.clone()),
                ("courseid".to_string(), course.course_id.clone()),
                ("knowledgeid".to_string(), point.id.clone()),
                ("ut".to_string(), "s".to_string()),
                ("cpi".to_string(), course.cpi.clone()),
                ("v".to_string(), "2025-0424-1038-3".to_string()),
                ("mooc2".to_string(), "1".to_string()),
                ("num".to_string(), num.to_string()),
            ];
            let resp = match self.get(CARDS_URL, &query, &[], 5).await {
                Ok(r) => r,
                Err(e) => {
                    log::error!("获取任务卡片请求失败: {}", e);
                    return (vec![], JobInfo::default(), false);
                }
            };
            if resp.status != 200 {
                log::error!("获取任务卡片失败, HTTP 状态码: {}", resp.status);
                return (vec![], JobInfo::default(), false);
            }

            let (mut jobs, info, not_open) = decode_course_card(&resp.text);
            if not_open {
                return (vec![], info.unwrap_or_default(), true);
            }
            job_list.append(&mut jobs);
            if let Some(info) = info {
                merged_info = info;
            }
        }

        if job_list.is_empty() {
            self.study_emptypage(course, point).await;
        }

        (job_list, merged_info, false)
    }

    pub async fn study_emptypage(&self, course: &Course, point: &Point) -> StudyResult {
        let query = vec![
            ("courseId".to_string(), course.course_id.clone()),
            ("clazzid".to_string(), course.clazz_id.clone()),
            ("chapterId".to_string(), point.id.clone()),
            ("cpi".to_string(), course.cpi.clone()),
            ("verificationcode".to_string(), String::new()),
            ("mooc2".to_string(), "1".to_string()),
            ("microTopicId".to_string(), "0".to_string()),
            ("editorPreview".to_string(), "0".to_string()),
        ];
        match self.get(EMPTYPAGE_URL, &query, &[], 8).await {
            Ok(resp) if resp.status == 200 => StudyResult::Success,
            Ok(_) => StudyResult::Error,
            Err(_) => StudyResult::Error,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_course(course_id: &str, clazz_id: &str, title: &str) -> Course {
        Course {
            id: format!("c-{course_id}-{clazz_id}"),
            info: "info".into(),
            roleid: "3".into(),
            clazz_id: clazz_id.into(),
            course_id: course_id.into(),
            cpi: "405606059".into(),
            title: title.into(),
            desc: "desc".into(),
            teacher: "teacher".into(),
        }
    }

    #[test]
    fn course_list_extracts_9_fields_and_skips_not_open() {
        let html = r#"
        <html><body>
          <div class="course" id="row1" info="i1" roleid="3">
            <a href="https://mooc2-ans.chaoxing.com/visit/courses?courseid=100&amp;cpi=405606059&amp;clazzid=200">
              <span class="course-name" title="高等数学 &amp; 线性代数">错误标题文本</span>
            </a>
            <p class="margint10" title="课程简介">简介文本</p>
            <p class="color3" title="张老师">张老师</p>
            <input class="clazzId" value="200" />
            <input class="courseId" value="100" />
          </div>
          <div class="course" id="row2" info="i2" roleid="1">
            <span class="not-open-tip-wrap"><a class="not-open-tip">未开放</a></span>
            <input class="clazzId" value="201" />
            <input class="courseId" value="101" />
          </div>
          <div class="course" id="row3" info="i3" roleid="2">
            <div class="not-open-tip">未开课</div>
            <input class="clazzId" value="202" />
            <input class="courseId" value="102" />
          </div>
          <div class="course" id="row4" info="i4" roleid="3">
            <a href="/course?cpi=777"></a>
            <span class="course-name" title="无描述课程"></span>
            <p class="color3" title="李老师"></p>
            <input class="clazzId" value="203" />
            <input class="courseId" value="103" />
          </div>
        </body></html>
        "#;
        let courses = decode_course_list(html);
        assert_eq!(courses.len(), 2);
        let c0 = &courses[0];
        assert_eq!(c0.id, "row1");
        assert_eq!(c0.info, "i1");
        assert_eq!(c0.roleid, "3");
        assert_eq!(c0.clazz_id, "200");
        assert_eq!(c0.course_id, "100");
        assert_eq!(c0.cpi, "405606059");
        assert_eq!(c0.title, "高等数学 & 线性代数");
        assert_eq!(c0.desc, "课程简介");
        assert_eq!(c0.teacher, "张老师");

        // `cpi` at end of href (no trailing &) and missing `p.margint10` are handled safely.
        let c1 = &courses[1];
        assert_eq!(c1.cpi, "777");
        assert_eq!(c1.desc, "");
        assert_eq!(c1.teacher, "李老师");

        assert!(decode_course_list("<div></div>").is_empty());
    }

    #[test]
    fn course_folder_direct_children_and_nonempty_fileid() {
        let html = r#"
        <ul class="file-list">
          <li fileid="101"><input class="rename-input" value="计算机类" /></li>
          <li><input class="rename-input" value="无fileid" /></li>
          <li fileid=""><input class="rename-input" value="空fileid" /></li>
          <li fileid="102">
            <ul class="other-list"><li fileid="999">嵌套非直接子项</li></ul>
            <input class="rename-input" value="第二文件夹" />
          </li>
        </ul>
        <ul class="file-list"><li fileid="103">第三个文件夹</li></ul>
        "#;
        let folders = decode_course_folder(html);
        assert_eq!(
            folders,
            vec![
                ("101".to_string(), "计算机类".to_string()),
                ("102".to_string(), "第二文件夹".to_string()),
                ("103".to_string(), "".to_string()),
            ]
        );
    }

    #[test]
    fn course_point_rules_and_lock_flags() {
        let html = r#"
        <div class="chapter_unit">
          <ul>
            <li>
              <div class="chapter">
                <div id="cur123456">
                  <a class="clicktitle">  第一
第二  </a>
                  <input class="knowledgeJobCount" value="3" />
                  <span class="bntHoverTips">解锁 已完成</span>
                </div>
              </div>
            </li>
            <li>
              <div id="cur456">
                <a class="clicktitle">普通章节</a>
                <span class="bntHoverTips">已完成</span>
              </div>
            </li>
            <li>
              <div id="cur789">
                <a class="clicktitle">锁定章节</a>
                <span class="bntHoverTips">点击解锁</span>
              </div>
            </li>
            <li><div id="notcur">跳过</div></li>
            <li><span>无 div</span></li>
          </ul>
        </div>
        <div class="chapter_unit">
          <li><div id="cur21"><a class="clicktitle">第二单元点</a></div></li>
        </div>
        "#;
        let cp = decode_course_point(html);
        assert!(cp.has_locked);
        assert_eq!(cp.points.len(), 4);

        let p0 = &cp.points[0];
        assert_eq!(p0.id, "123456");
        // `\n` removed (not replaced with space), then trimmed; internal space between `二` and `章`... here `第二` directly concatenates.
        assert_eq!(p0.title, "第一第二");
        assert_eq!(p0.job_count, json!("3"));
        // Input exists -> need_unlock stays false even though span contains 解锁.
        assert!(!p0.need_unlock);
        assert!(p0.has_finished);

        let p1 = &cp.points[1];
        assert_eq!(p1.id, "456");
        assert_eq!(p1.job_count, json!(1));
        assert!(!p1.need_unlock);
        assert!(p1.has_finished);

        let p2 = &cp.points[2];
        assert_eq!(p2.id, "789");
        assert!(p2.need_unlock);
        assert!(!p2.has_finished);

        assert_eq!(cp.points[3].id, "21");
    }

    #[test]
    fn course_point_not_locked_when_no_unlock_points() {
        let html = r#"<div class="chapter_unit"><li><div id="cur1"><a class="clicktitle">t</a></div></li></div>"#;
        let cp = decode_course_point(html);
        assert!(!cp.has_locked);
        assert_eq!(cp.points.len(), 1);
        assert_eq!(cp.points[0].job_count, json!(1));
    }

    fn card_html(inner_json: &str) -> String {
        // Real mArg script is single-line (regex is not dotall, only ASCII spaces stripped).
        let single_line = inner_json.replace(['\n', '\r'], " ");
        format!("<script>window.mArg = {{{single_line}}};</script>")
    }

    #[test]
    fn card_not_open_and_marg_extraction_edge_cases() {
        assert_eq!(
            decode_course_card("<p>章节未开放</p><script>mArg={'a':1};</script>"),
            (vec![], None, true)
        );
        assert_eq!(decode_course_card("<html></html>"), (vec![], None, false));
        assert_eq!(
            decode_course_card("<script>mArg={\"defaults\":{}};</script>"),
            (vec![], None, false)
        );
        // Empty object `{}` is falsy -> no jobs, no job_info.
        assert_eq!(
            decode_course_card("<script>mArg={};</script>"),
            (vec![], None, false)
        );

        // Spaces stripped inside string values before JSON parse.
        let html = r#"<script>var mArg = { "defaults": { "ktoken": "ab cd" }, "attachments": [] };</script>"#;
        let (jobs, info, not_open) = decode_course_card(html);
        assert!(jobs.is_empty());
        assert!(!not_open);
        assert_eq!(info.unwrap().ktoken, json!("abcd"));

        // Multi-line mArg must NOT match (NO dotall).
        let multiline = "<script>mArg={\n\"defaults\":{\"ktoken\":\"x\"}\n};</script>";
        assert_eq!(decode_course_card(multiline), (vec![], None, false));
    }

    #[test]
    fn card_defaults_extraction_and_null_preservation() {
        let html = card_html(
            r#""defaults": {"ktoken": "tok", "cpi": null, "reportTimeInterval": 30}, "attachments": []"#,
        );
        let (jobs, info, not_open) = decode_course_card(&html);
        assert!(jobs.is_empty());
        assert!(!not_open);
        let info = info.expect("defaults present");
        assert_eq!(info.ktoken, json!("tok"));
        assert_eq!(info.cpi, Value::Null);
        assert_eq!(info.reportTimeInterval, json!(30));
        assert_eq!(info.mtEnc, json!(""));
        assert_eq!(info.cardid, json!(""));

        // Empty defaults object -> job_info None.
        let html2 = card_html(r#""defaults": {}, "attachments": []"#);
        assert_eq!(decode_course_card(&html2).1, None);
    }

    #[test]
    fn attachment_video_fields_and_passed_and_mid_skips() {
        let html = card_html(
            r#"
            "defaults": {"knowledgeid": "999"},
            "attachments": [
              {
                "type": "video", "job": {"id": 1}, "isPassed": true, "mid": "m0", "jobid": "skip"
              },
              {
                "type": "video", "job": {"id": 2}, "jobid": "j1", "mid": "m0", "objectId": "obj123",
                "otherInfo": "nodeId_104-cpi_55&courseId=100&extra=1",
                "aid": 77, "playTime": 12000, "attDuration": "50", "attDurationEnc": "encd",
                "videoFaceCaptureEnc": "face",
                "property": {"name": "视频标题", "rt": "0.9"}
              },
              {
                "type": "video", "job": {"id": 3}, "jobid": "missing_mid",
                "property": {"name": "转码失败"}
              },
              {
                "type": "video", "job": {"id": 4}, "jobid": "null_mid", "mid": null,
                "property": {"name": "空mid"}
              }
            ]
            "#,
        );
        let (jobs, info, not_open) = decode_course_card(&html);
        assert!(!not_open);
        assert_eq!(info.unwrap().knowledgeid, json!("999"));
        assert_eq!(jobs.len(), 2);
        assert_eq!(jobs[1].jobid, "null_mid");
        assert_eq!(jobs[1].mid, json!(null));
        let v = &jobs[0];
        assert_eq!(v.kind, "video");
        assert_eq!(v.jobid, "j1");
        assert_eq!(v.name, "视频标题");
        assert_eq!(v.otherinfo, "nodeId_104-cpi_55");
        assert_eq!(v.mid, json!("m0"));
        assert_eq!(v.objectid, "obj123");
        assert_eq!(v.aid, json!(77));
        assert_eq!(v.play_time, Some(json!(12000)));
        assert_eq!(v.rt, Some(json!("0.9")));
        assert_eq!(v.att_duration, Some(json!("50")));
        assert_eq!(v.att_duration_enc, Some(json!("encd")));
        assert_eq!(v.video_face_capture_enc, "face");
    }

    #[test]
    fn attachment_video_default_values() {
        let html = card_html(
            r#""attachments": [{"type": "Video", "job": "x", "mid": 555, "property": {}}]"#,
        );
        let (jobs, info, _) = decode_course_card(&html);
        assert!(info.is_none());
        assert_eq!(jobs.len(), 1);
        let v = &jobs[0];
        assert_eq!(v.jobid, "");
        assert_eq!(v.name, "");
        assert_eq!(v.mid, json!(555));
        assert_eq!(v.objectid, "");
        assert_eq!(v.aid, json!(""));
        assert_eq!(v.play_time, Some(json!(0)));
        assert_eq!(v.rt, Some(json!("")));
        assert_eq!(v.att_duration, Some(json!("")));
        assert_eq!(v.att_duration_enc, Some(json!("")));
        assert_eq!(v.video_face_capture_enc, "");
    }

    #[test]
    fn attachment_live_detection_precedence_and_fields() {
        // Video with property.liveId present (even empty string) becomes live.
        let html = card_html(
            r#""attachments": [
              {
                "type": "video", "job": 1, "id": 8888, "objectId": "objL",
                "otherInfo": "a=1&b=2",
                "property": {"title": "直播课", "liveId": "", "streamName": "st1"}
              },
              {
                "type": "LIVESTREAM", "job": 1, "jobid": "job-live-2",
                "property": {"name": "备用名"}
              },
              {
                "type": "document", "job": 1, "property": {"resourceType": "live", "vdoid": "v1"}
              }
            ]"#,
        );
        let (jobs, _, _) = decode_course_card(&html);
        assert_eq!(jobs.len(), 3);

        let l0 = &jobs[0];
        assert_eq!(l0.kind, "live");
        assert_eq!(l0.jobid, "8888"); // jobid key absent -> str(card.id)
        assert_eq!(l0.name, "直播课");
        assert_eq!(l0.otherinfo, "a=1");
        assert_eq!(l0.objectid, "objL");
        assert_eq!(l0.live_id, Some(json!("")));
        assert_eq!(l0.stream_name, Some(json!("st1")));
        assert_eq!(
            l0.property.as_ref().unwrap()["liveId"],
            json!("")
        );

        let l1 = &jobs[1];
        assert_eq!(l1.jobid, "job-live-2");
        assert_eq!(l1.name, "备用名"); // property.title absent -> property.name
        assert_eq!(l1.live_id, Some(Value::Null));

        assert_eq!(jobs[2].kind, "live");
        assert_eq!(jobs[2].name, "未知直播"); // neither title nor name

        // Live without `job` and without read eligibility is dropped.
        let html_no_job = card_html(
            r#""attachments": [{"type": "live", "property": {"liveId": "123"}}]"#,
        );
        assert!(decode_course_card(&html_no_job).0.is_empty());
    }

    #[test]
    fn attachment_document_work_and_read_branches() {
        let html = card_html(
            r#""attachments": [
              {
                "type": "document", "job": "ok", "jobid": "dj1", "jtoken": "jt",
                "mid": "dmid", "enc": "denc", "aid": "daid", "objectId": "WRONG_UPPER",
                "otherInfo": "nodeId_11-cpi_22&courseId=5",
                "property": {"objectid": "doc_obj_lower"}
              },
              {
                "type": "workid", "job": "ok", "jobid": "", "enc": "wenc",
                "otherInfo": "nodeId_12-cpi_22&courseId=5",
                "property": {"_jobid": "work-abc", "workid": "abc"}
              },
              {
                "type": "WORKID", "job": null, "jobid": "",
                "otherInfo": "nodeId_13-cpi_22&courseId=5",
                "property": {"workid": "barehex"}
              },
              {
                "type": "read", "job": null, "jobid": "rj1", "jtoken": "rjt",
                "otherInfo": "nodeId_14&courseId=5",
                "property": {"title": "阅读材料", "id": "rid14", "read": false}
              },
              {
                "type": "read", "job": null, "property": {"title": "已读", "read": true}
              },
              {
                "type": "READ", "job": null, "property": {"title": "大写不算", "read": false}
              },
              {
                "type": "read", "job": "non-null", "property": {"title": "有job被丢弃", "read": false}
              },
              {
                "type": "exam", "job": "x", "property": {}
              }
            ]"#,
        );
        let (jobs, _, _) = decode_course_card(&html);
        assert_eq!(jobs.len(), 4);

        let d = &jobs[0];
        assert_eq!(d.kind, "document");
        assert_eq!(d.jobid, "dj1");
        assert_eq!(d.jtoken, "jt");
        assert_eq!(d.mid, json!("dmid"));
        assert_eq!(d.enc, "denc");
        assert_eq!(d.aid, json!("daid"));
        assert_eq!(d.objectid, "doc_obj_lower");
        assert_eq!(d.otherinfo, "nodeId_11-cpi_22");

        let w1 = &jobs[1];
        assert_eq!(w1.kind, "workid");
        assert_eq!(w1.jobid, "work-abc");
        assert_eq!(w1.otherinfo, "nodeId_12-cpi_22");
        assert_eq!(w1.enc, "wenc");

        let w2 = &jobs[2];
        assert_eq!(w2.jobid, "barehex");
        // `job` is null -> otherInfo NOT truncated.
        assert_eq!(w2.otherinfo, "nodeId_13-cpi_22&courseId=5");
        assert_eq!(w2.mid, json!(""));

        let r = &jobs[3];
        assert_eq!(r.kind, "read");
        assert_eq!(r.title, "阅读材料");
        assert_eq!(r.id, "rid14");
        assert_eq!(r.jobid, "rj1");
        assert_eq!(r.jtoken, "rjt");
        assert_eq!(r.otherinfo, "nodeId_14&courseId=5");
    }

    #[test]
    fn work_jobid_fallback_priority() {
        // Truthy card.jobid wins; falsy _jobid falls through to workid; nothing -> "".
        let html = card_html(
            r#""attachments": [
              {"type": "workid", "job": null, "jobid": "direct", "property": {"_jobid": "work-x"}},
              {"type": "workid", "job": null, "jobid": null, "property": {"_jobid": "", "workid": "w-last"}},
              {"type": "workid", "job": null, "property": null}
            ]"#,
        );
        let (jobs, _, _) = decode_course_card(&html);
        assert_eq!(jobs.len(), 3);
        assert_eq!(jobs[0].jobid, "direct");
        assert_eq!(jobs[1].jobid, "w-last");
        assert_eq!(jobs[2].jobid, "");
    }

    #[test]
    fn filter_courses_dedup_all_and_errors() {
        let all = vec![
            sample_course("101", "c1", "数学"),
            sample_course("101", "c2", "数学(另一班)"),
            sample_course("101", "c1", "数学重复"),
            sample_course("202", "c3", "英语"),
        ];

        // `all` dedups by (courseId, clazzId) first-seen and keeps both classes of 101.
        let res = filter_courses(&all, &[" all ".to_string()]).unwrap();
        assert_eq!(res.len(), 3);
        assert_eq!(res[0].clazz_id, "c1");
        assert_eq!(res[1].clazz_id, "c2");
        assert_eq!(res[2].course_id, "202");

        let star = filter_courses(&all, &["*".to_string()]).unwrap();
        assert_eq!(star.len(), 3);

        // Match by courseId only -> all classes of matched courseId are included.
        let one = filter_courses(&all, &["101".to_string(), "101".to_string()]).unwrap();
        assert_eq!(one.len(), 2);
        assert!(one.iter().all(|c| c.course_id == "101"));

        // Title or clazzId does NOT match.
        assert!(filter_courses(&all, &["数学".to_string()]).is_err());
        assert!(filter_courses(&all, &["c1".to_string()]).is_err());
        assert!(filter_courses(&all, &["ALL".to_string()]).is_err());

        // all/* mixing error.
        let mix_err = filter_courses(&all, &["all".to_string(), "101".to_string()]).unwrap_err();
        assert_eq!(mix_err, "all / * 表示全部课程, 不能和课程ID混写: all, 101");

        let both_err = filter_courses(&all, &["all".to_string(), "*".to_string()]).unwrap_err();
        assert_eq!(both_err, "all / * 表示全部课程, 不能和课程ID混写: all, *");

        // Empty or whitespace-only error includes exact prefix and formatted list.
        for bad in [vec![], vec!["".to_string(), "  ".to_string()]] {
            let err = filter_courses(&all, &bad).unwrap_err();
            assert!(err.starts_with(
                "未指定要学习的课程。请填写课程ID, 或使用 course_list = all 学习全部课程。\n"
            ));
            assert!(err.contains("  ID: 101 班级ID: c1 课程名: 数学"));
        }

        // Unmatched error lists unmatched IDs in input order and never silently falls back.
        let unmatched_err = filter_courses(
            &all,
            &["999".to_string(), "101".to_string(), "888".to_string()],
        )
        .unwrap_err();
        assert_eq!(
            unmatched_err,
            format!(
                "课程ID 999, 888 不在当前账号的课程列表中（course_list 只接受 courseId, 课程名无效）, 本次未启动任何刷课任务。可用课程如下:\n{}",
                format_course_list(&all)
            )
        );
    }
}
