use configparser::ini::{Ini, IniDefault};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::Path;

pub fn str_to_bool(v: &str) -> bool {
    matches!(
        v.trim().to_lowercase().as_str(),
        "1" | "true" | "yes" | "y" | "on"
    )
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CommonConfig {
    pub use_cookies: bool,
    pub cookies: String,
    pub username: String,
    pub password: String,
    pub course_list: Vec<String>,
    pub course_list_raw: String,
    pub speed: f64,
    pub jobs: usize,
    pub notopen_action: String,
    pub retry_interval: f64,
    pub auto_sign: bool,
    pub work_redo_enabled: bool,
    pub work_max_retries: usize,
    pub add_learning_count: bool,
    pub target_count: i64,
}

impl Default for CommonConfig {
    fn default() -> Self {
        Self {
            use_cookies: false,
            cookies: String::new(),
            username: String::new(),
            password: String::new(),
            course_list: Vec::new(),
            course_list_raw: String::new(),
            speed: 1.0,
            jobs: 4,
            notopen_action: "retry".to_string(),
            retry_interval: 1.0,
            auto_sign: false,
            work_redo_enabled: false,
            work_max_retries: 3,
            add_learning_count: false,
            target_count: 100,
        }
    }
}

/// Speed presets supported by the official Chaoxing video player.
pub const SPEED_PRESETS: [f64; 4] = [1.0, 1.25, 1.5, 2.0];

/// Snap any requested speed to the closest official Chaoxing player preset.
pub fn normalize_speed(v: f64) -> f64 {
    if !v.is_finite() || v <= 0.0 {
        return 1.0;
    }
    SPEED_PRESETS
        .iter()
        .copied()
        .min_by(|a, b| {
            let da = (a - v).abs();
            let db = (b - v).abs();
            da.partial_cmp(&db)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal))
        })
        .unwrap_or(1.0)
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AppConfig {
    pub common: CommonConfig,
    pub tiku: BTreeMap<String, String>,
}

impl AppConfig {
    pub fn default_tiku() -> BTreeMap<String, String> {
        let pairs = [
            ("provider", "AI"),
            ("check_llm_connection", "true"),
            ("submit", "false"),
            ("cover_rate", "0.9"),
            ("delay", "1.0"),
            ("endpoint", ""),
            ("key", ""),
            ("model", ""),
            ("min_interval_seconds", "3"),
            ("http_proxy", ""),
            ("true_list", "正确,对,√,是"),
            ("false_list", "错误,错,×,否,不对,不正确"),
        ];
        pairs
            .into_iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }

    pub fn with_defaults() -> Self {
        Self {
            common: CommonConfig::default(),
            tiku: Self::default_tiku(),
        }
    }

    pub fn load_from_file(path: impl AsRef<Path>) -> anyhow::Result<Self> {
        let path_ref = path.as_ref();
        // Match Python configparser defaults: inline_comment_prefixes=None (only whole-line ;/# comments)
        let mut defaults = IniDefault::default();
        defaults.enable_inline_comments = false;
        let mut ini = Ini::new_from_defaults(defaults);
        // Strip UTF-8 BOM (e.g. from Windows Notepad) so the first section header parses cleanly.
        let raw_text = std::fs::read_to_string(path_ref)?;
        let clean_text = raw_text.trim_start_matches('\u{feff}').to_string();
        ini.read(clean_text)
            .map_err(|e| anyhow::anyhow!(e))?;
        let mut cfg = Self::with_defaults();

        if let Some(common) = ini.get_map_ref().get("common") {
            let get = |k: &str| common.get(k).and_then(|v| v.as_deref()).map(|s| s.trim().to_string());
            if let Some(v) = get("use_cookies") {
                cfg.common.use_cookies = str_to_bool(&v);
            }
            if let Some(v) = get("cookies") {
                cfg.common.cookies = v;
            }
            if let Some(v) = get("username") {
                cfg.common.username = v;
            }
            if let Some(v) = get("password") {
                cfg.common.password = v;
            }
            if let Some(raw) = common.get("course_list").and_then(|v| v.as_deref()) {
                cfg.common.course_list_raw = raw.trim().to_string();
                cfg.common.course_list = raw
                    .split(',')
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
                    .collect();
            }
            if let Some(v) = get("speed").and_then(|s| s.parse::<f64>().ok()) {
                cfg.common.speed = normalize_speed(v);
            }
            if let Some(v) = get("jobs").and_then(|s| s.parse::<usize>().ok()) {
                cfg.common.jobs = v.max(1);
            }
            if let Some(v) = get("notopen_action") {
                cfg.common.notopen_action = v;
            }
            if let Some(v) = get("retry_interval").and_then(|s| s.parse::<f64>().ok()) {
                cfg.common.retry_interval = v;
            }
            if let Some(v) = get("auto_sign") {
                cfg.common.auto_sign = str_to_bool(&v);
            }
            if let Some(v) = get("work_redo_enabled") {
                cfg.common.work_redo_enabled = str_to_bool(&v);
            }
            if let Some(v) = get("work_max_retries").and_then(|s| s.parse::<usize>().ok()) {
                cfg.common.work_max_retries = v;
            }
            if let Some(v) = get("add_learning_count") {
                cfg.common.add_learning_count = str_to_bool(&v);
            }
            if let Some(v) = get("target_count").and_then(|s| s.parse::<i64>().ok()) {
                cfg.common.target_count = v;
            }
            // Preserve any extra common keys not modeled? Modeled ones suffice.
        }

        if let Some(tiku) = ini.get_map_ref().get("tiku") {
            for (k, v) in tiku {
                if let Some(val) = v {
                    if cfg.tiku.contains_key(k.as_str()) {
                        cfg.tiku.insert(k.clone(), val.trim().to_string());
                    }
                }
            }
        }
        // Only OpenAI-compatible AI is supported; legacy provider strings are normalized to AI.
        cfg.tiku.insert("provider".into(), "AI".into());
        Ok(cfg)
    }

    pub fn to_ini_string(&self) -> String {
        let b = |v: bool| if v { "true".to_string() } else { "false".to_string() };
        let cl = if self.common.course_list_raw.trim().is_empty() {
            self.common.course_list.join(",")
        } else {
            self.common.course_list_raw.clone()
        };
        let mut out = String::from("[common]\n");
        out.push_str(&format!("use_cookies={}\n", b(self.common.use_cookies)));
        out.push_str(&format!("cookies={}\n", self.common.cookies));
        out.push_str(&format!("username={}\n", self.common.username));
        out.push_str(&format!("password={}\n", self.common.password));
        out.push_str(&format!("course_list={}\n", cl));
        out.push_str(&format!("speed={}\n", self.common.speed));
        out.push_str(&format!("jobs={}\n", self.common.jobs));
        out.push_str(&format!("notopen_action={}\n", self.common.notopen_action));
        out.push_str(&format!("retry_interval={}\n", self.common.retry_interval));
        out.push_str(&format!("auto_sign={}\n", b(self.common.auto_sign)));
        out.push_str(&format!("work_redo_enabled={}\n", b(self.common.work_redo_enabled)));
        out.push_str(&format!("work_max_retries={}\n", self.common.work_max_retries));
        out.push_str(&format!("add_learning_count={}\n", b(self.common.add_learning_count)));
        out.push_str(&format!("target_count={}\n", self.common.target_count));

        out.push_str("\n[tiku]\n");
        for k in Self::default_tiku().keys() {
            if let Some(v) = self.tiku.get(k) {
                out.push_str(&format!("{k}={v}\n"));
            }
        }
        out
    }

    pub fn save_to_file(&self, path: impl AsRef<Path>) -> anyhow::Result<()> {
        if let Some(parent) = path.as_ref().parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(path, self.to_ini_string())?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ini_roundtrip_preserves_types_and_strips_legacy_providers() {
        let mut cfg = AppConfig::with_defaults();
        cfg.common.username = "13800138000".into();
        cfg.common.password = "MyP@ss!".into();
        cfg.common.speed = 1.5;
        cfg.tiku.insert("tokens".into(), "abc,def".into());
        cfg.tiku.insert("siliconflow_key".into(), "sf-secret".into());
        let tmp = std::env::temp_dir().join(format!("chaoxing_cfg_test_{}.ini", std::process::id()));
        let text = format!("{}\nlegacy=1\n", cfg.to_ini_string());
        std::fs::write(&tmp, text).unwrap();
        let loaded = AppConfig::load_from_file(&tmp).unwrap();
        // Legacy keys are ignored on load and omitted on save.
        assert!(loaded.tiku.get("tokens").is_none());
        assert!(loaded.tiku.get("siliconflow_key").is_none());
        let roundtrip = loaded.to_ini_string();
        assert!(!roundtrip.contains("siliconflow_key"));
        assert!(roundtrip.contains("provider=AI"));

        cfg.save_to_file(&tmp).unwrap();
        let loaded2 = AppConfig::load_from_file(&tmp).unwrap();
        std::fs::remove_file(&tmp).ok();
        assert_eq!(loaded2.common.username, "13800138000");
        assert_eq!(loaded2.common.password, "MyP@ss!");
        assert_eq!(loaded2.common.speed, 1.5);
        assert_eq!(loaded2.tiku.get("provider").map(|s| s.as_str()), Some("AI"));
        assert!(!loaded2.common.use_cookies);
    }

    #[test]
    fn speed_snaps_to_official_player_presets() {
        assert_eq!(normalize_speed(1.0), 1.0);
        assert_eq!(normalize_speed(1.25), 1.25);
        assert_eq!(normalize_speed(1.5), 1.5);
        assert_eq!(normalize_speed(2.0), 2.0);
        assert_eq!(normalize_speed(1.3), 1.25);
        assert_eq!(normalize_speed(1.8), 2.0);
        assert_eq!(normalize_speed(0.75), 1.0);
        assert_eq!(normalize_speed(0.4), 1.0);
        assert_eq!(normalize_speed(3.5), 2.0);
        assert_eq!(normalize_speed(f64::NAN), 1.0);

        let tmp = std::env::temp_dir().join(format!("chaoxing_speed_test_{}.ini", std::process::id()));
        std::fs::write(&tmp, "[common]\nspeed=0.75\n").unwrap();
        assert_eq!(AppConfig::load_from_file(&tmp).unwrap().common.speed, 1.0);
        std::fs::write(&tmp, "[common]\nspeed=1.25\n").unwrap();
        assert_eq!(AppConfig::load_from_file(&tmp).unwrap().common.speed, 1.25);
        // Windows Notepad writes UTF-8 BOM: [common] must still parse and 1.3 snaps to 1.25.
        std::fs::write(&tmp, "\u{feff}[common]\nspeed=1.3\nusername=u123\n").unwrap();
        let cfg_bom = AppConfig::load_from_file(&tmp).unwrap();
        assert_eq!(cfg_bom.common.speed, 1.25);
        assert_eq!(cfg_bom.common.username, "u123");
        std::fs::remove_file(&tmp).ok();
    }
}
