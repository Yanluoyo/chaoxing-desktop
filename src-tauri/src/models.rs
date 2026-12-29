use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Course {
    #[serde(rename = "id")]
    pub id: String,
    #[serde(rename = "info")]
    pub info: String,
    #[serde(rename = "roleid")]
    pub roleid: String,
    #[serde(rename = "clazzId")]
    pub clazz_id: String,
    #[serde(rename = "courseId")]
    pub course_id: String,
    #[serde(rename = "cpi")]
    pub cpi: String,
    #[serde(rename = "title")]
    pub title: String,
    #[serde(rename = "desc")]
    pub desc: String,
    #[serde(rename = "teacher")]
    pub teacher: String,
}

impl Course {
    pub fn key(&self) -> (String, String) {
        (self.course_id.clone(), self.clazz_id.clone())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Point {
    pub id: String,
    pub title: String,
    #[serde(rename = "jobCount")]
    pub job_count: Value,
    #[serde(rename = "has_finished")]
    pub has_finished: bool,
    #[serde(rename = "need_unlock")]
    pub need_unlock: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CoursePoint {
    #[serde(rename = "hasLocked")]
    pub has_locked: bool,
    pub points: Vec<Point>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum StudyResult {
    Success = 0,
    Forbidden = 1,
    Error = 2,
    Timeout = 3,
}

impl StudyResult {
    pub fn is_success(self) -> bool {
        self == Self::Success
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ChapterResult {
    Success,
    Error,
    NotOpen,
    Pending,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Job {
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(default)]
    pub jobid: String,
    #[serde(default)]
    pub name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub title: String,
    #[serde(default)]
    pub otherinfo: String,
    #[serde(default)]
    pub mid: Value,
    #[serde(default)]
    pub objectid: String,
    #[serde(default)]
    pub aid: Value,
    #[serde(default, rename = "playTime", skip_serializing_if = "Option::is_none")]
    pub play_time: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rt: Option<Value>,
    #[serde(default, rename = "attDuration", skip_serializing_if = "Option::is_none")]
    pub att_duration: Option<Value>,
    #[serde(default, rename = "attDurationEnc", skip_serializing_if = "Option::is_none")]
    pub att_duration_enc: Option<Value>,
    #[serde(default, rename = "videoFaceCaptureEnc", skip_serializing_if = "String::is_empty")]
    pub video_face_capture_enc: String,
    #[serde(default)]
    pub jtoken: String,
    #[serde(default)]
    pub enc: String,
    #[serde(default)]
    pub id: String,
    #[serde(default, rename = "liveId", skip_serializing_if = "Option::is_none")]
    pub live_id: Option<Value>,
    #[serde(default, rename = "streamName", skip_serializing_if = "Option::is_none")]
    pub stream_name: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub property: Option<Value>,
}

#[allow(non_snake_case)]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct JobInfo {
    pub ktoken: Value,
    pub mtEnc: Value,
    pub reportTimeInterval: Value,
    pub defenc: Value,
    pub cardid: Value,
    pub cpi: Value,
    pub qnenc: Value,
    pub knowledgeid: Value,
}

impl Default for JobInfo {
    fn default() -> Self {
        Self {
            ktoken: json!(""),
            mtEnc: json!(""),
            reportTimeInterval: json!(60),
            defenc: json!(""),
            cardid: json!(""),
            cpi: json!(""),
            qnenc: json!(""),
            knowledgeid: json!(""),
        }
    }
}

impl JobInfo {
    pub fn get_str(&self, key: &str) -> String {
        let v = match key {
            "ktoken" => &self.ktoken,
            "mtEnc" => &self.mtEnc,
            "reportTimeInterval" => &self.reportTimeInterval,
            "defenc" => &self.defenc,
            "cardid" => &self.cardid,
            "cpi" => &self.cpi,
            "qnenc" => &self.qnenc,
            "knowledgeid" => &self.knowledgeid,
            _ => return String::new(),
        };
        value_to_string(v)
    }

    pub fn to_map(&self) -> serde_json::Map<String, Value> {
        let mut m = serde_json::Map::new();
        m.insert("ktoken".into(), self.ktoken.clone());
        m.insert("mtEnc".into(), self.mtEnc.clone());
        m.insert("reportTimeInterval".into(), self.reportTimeInterval.clone());
        m.insert("defenc".into(), self.defenc.clone());
        m.insert("cardid".into(), self.cardid.clone());
        m.insert("cpi".into(), self.cpi.clone());
        m.insert("qnenc".into(), self.qnenc.clone());
        m.insert("knowledgeid".into(), self.knowledgeid.clone());
        m
    }
}

pub fn value_to_string(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

pub fn value_truthy(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().map(|f| f != 0.0).unwrap_or(false),
        Value::String(s) => !s.is_empty(),
        Value::Array(a) => !a.is_empty(),
        Value::Object(o) => !o.is_empty(),
    }
}

/// Python-style str(x) for query/form params.
pub fn py_str(v: &Value) -> String {
    match v {
        Value::Null => "None".to_string(),
        Value::Bool(b) => if *b { "True".into() } else { "False".into() },
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}
