pub mod agl_table;
pub mod answer_check;
pub mod auth;
pub mod cipher;
pub mod client;
pub mod config;
pub mod course;
pub mod font;
pub mod jobs;
pub mod models;
pub mod process;
pub mod runner;
pub mod standard_names;
pub mod tiku;

use client::Chaoxing;
use config::AppConfig;
use models::Course;
use serde::Serialize;
use std::path::PathBuf;
use std::sync::{Arc, OnceLock};
use tauri::{AppHandle, Emitter, Manager};
use tiku::TikuManager;
use tokio_util::sync::CancellationToken;

static APP_HANDLE: OnceLock<AppHandle> = OnceLock::new();

struct BridgeLogger;

impl log::Log for BridgeLogger {
    fn enabled(&self, metadata: &log::Metadata) -> bool {
        metadata.level() <= log::Level::Info
    }

    fn log(&self, record: &log::Record) {
        if !self.enabled(record.metadata()) {
            return;
        }
        let msg = format!("{}", record.args());
        if let Some(app) = APP_HANDLE.get() {
            let _ = app.emit(
                "app-event",
                runner::AppEvent::Log {
                    level: record.level().to_string().to_lowercase(),
                    message: msg,
                },
            );
        } else {
            println!("[{}] {}", record.level(), msg);
        }
    }

    fn flush(&self) {}
}

static LOGGER: BridgeLogger = BridgeLogger;

pub(crate) fn emit_event(ev: runner::AppEvent) {
    if let Some(app) = APP_HANDLE.get() {
        let _ = app.emit("app-event", ev);
    }
}

pub struct AppState {
    pub work_dir: PathBuf,
    pub default_config_path: PathBuf,
    pub cx: tokio::sync::Mutex<Option<Arc<Chaoxing>>>,
    pub running_cancel: std::sync::Mutex<Option<CancellationToken>>,
}

#[derive(Debug, Serialize)]
pub struct ConfigLoadResult {
    pub config: AppConfig,
    pub path: String,
}

#[tauri::command]
async fn load_config(state: tauri::State<'_, AppState>, path: Option<String>) -> Result<ConfigLoadResult, String> {
    let target = match &path {
        Some(p) if !p.trim().is_empty() => PathBuf::from(p.trim()),
        _ => state.default_config_path.clone(),
    };
    if target.exists() {
        let cfg = AppConfig::load_from_file(&target).map_err(|e| format!("读取配置失败: {e}"))?;
        Ok(ConfigLoadResult {
            config: cfg,
            path: target.to_string_lossy().into_owned(),
        })
    } else {
        Ok(ConfigLoadResult {
            config: AppConfig::with_defaults(),
            path: target.to_string_lossy().into_owned(),
        })
    }
}

#[tauri::command]
async fn save_config(state: tauri::State<'_, AppState>, config: AppConfig, path: Option<String>) -> Result<String, String> {
    let target = match &path {
        Some(p) if !p.trim().is_empty() => PathBuf::from(p.trim()),
        _ => state.default_config_path.clone(),
    };
    config.save_to_file(&target).map_err(|e| format!("保存配置失败: {e}"))?;
    Ok(target.to_string_lossy().into_owned())
}

#[tauri::command]
async fn pick_config_file(
    state: tauri::State<'_, AppState>,
    save: bool,
    current_path: Option<String>,
) -> Result<Option<String>, String> {
    let default_name = current_path
        .as_deref()
        .and_then(|p| std::path::Path::new(p).file_name())
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "config.ini".to_string());
    let work_dir = state.work_dir.clone();
    let file = tokio::task::spawn_blocking(move || {
        let dlg = rfd::FileDialog::new()
            .add_filter("INI 配置", &["ini"])
            .set_directory(&work_dir);
        if save {
            dlg.set_file_name(&default_name).save_file()
        } else {
            dlg.pick_file()
        }
    })
    .await
    .map_err(|e| e.to_string())?;
    Ok(file.map(|p| p.to_string_lossy().into_owned()))
}

#[tauri::command]
async fn login_and_get_courses(
    app: AppHandle,
    state: tauri::State<'_, AppState>,
    config: AppConfig,
    config_path: Option<String>,
) -> Result<Vec<Course>, String> {
    let target_cfg = match &config_path {
        Some(p) if !p.trim().is_empty() => PathBuf::from(p.trim()),
        _ => state.default_config_path.clone(),
    };
    let existing_cx = {
        let guard = state.cx.lock().await;
        guard.clone()
    };
    let cx = match existing_cx {
        Some(existing) => existing,
        None => {
            let c = Arc::new(Chaoxing::new(target_cfg.clone()).map_err(|e| e.to_string())?);
            *state.cx.lock().await = Some(c.clone());
            c
        }
    };
    cx.set_config_path(target_cfg);
    if !config.common.cookies.trim().is_empty() {
        cx.set_cookies_str(&config.common.cookies);
    }
    cx.set_credentials(&config.common.username, &config.common.password);
    let (ok, msg) = cx.login(config.common.use_cookies).await;
    if !ok {
        log::warn!("登录失败: {msg}");
        return Err(msg);
    }
    cx.save_cookies_to_config();
    let courses = cx.get_course_list().await.map_err(|e| format!("获取课程列表失败: {e}"))?;
    let _ = app.emit("app-event", runner::AppEvent::Log {
        level: "info".to_string(),
        message: format!("获取到 {} 门课程（含不同班级条目）", courses.len()),
    });
    Ok(courses)
}

#[tauri::command]
async fn start_study(
    app: AppHandle,
    config: AppConfig,
    selected_courses: Vec<Course>,
    config_path: Option<String>,
) -> Result<(), String> {
    if selected_courses.is_empty() {
        return Err("请至少选择一门课程".to_string());
    }
    {
        let st = app.state::<AppState>();
        let guard = st.running_cancel.lock().unwrap();
        if guard.is_some() {
            return Err("已有任务正在运行，请先停止".to_string());
        }
    }
    // Optional LLM connectivity check before starting coursework jobs.
    let check_llm = config
        .tiku
        .get("check_llm_connection")
        .map(|s| s == "true")
        .unwrap_or(true);
    if check_llm {
        let probe_dir = app.state::<AppState>().work_dir.clone();
        let tiku_probe = TikuManager::from_config(&config.tiku, probe_dir.join("cache.json"));
        if !tiku_probe.disabled {
            let ok = tiku_probe.check_llm_connection().await;
            if !ok {
                log::warn!("启动前 AI 接口连接检查未通过");
                return Err("AI 接口连接检查未通过，请检查自动答题页的接口地址、API Key 和模型名称".into());
            }
        }
    }

    let cancel = CancellationToken::new();
    *app.state::<AppState>().running_cancel.lock().unwrap() = Some(cancel.clone());

    let work_dir = app.state::<AppState>().work_dir.clone();
    let target_cfg = match &config_path {
        Some(p) if !p.trim().is_empty() => PathBuf::from(p.trim()),
        _ => app.state::<AppState>().default_config_path.clone(),
    };
    let app_handle = app.clone();
    tokio::spawn(async move {
        let cx = {
            let st = app_handle.state::<AppState>();
            let guard = st.cx.lock().await;
            guard.clone()
        };
        let cx = match cx {
            Some(c) => c,
            None => Arc::new(Chaoxing::new(target_cfg.clone()).expect("build chaoxing client")),
        };
        cx.set_config_path(target_cfg);
        cx.set_credentials(&config.common.username, &config.common.password);
        if !config.common.cookies.trim().is_empty() {
            cx.set_cookies_str(&config.common.cookies);
        } else if config.common.use_cookies {
            cx.load_cookies_from_config();
        }
        cx.migrate_legacy_cookie_file();
        if !cx.config_file_path().exists() {
            let _ = config.save_to_file(cx.config_file_path());
        }

        let cache_path = work_dir.join("cache.json");
        let tiku = Arc::new(TikuManager::from_config(&config.tiku, cache_path));
        let runner_cfg = runner::RunnerConfig::from_app_config(&config);
        let emit_app = app_handle.clone();

        runner::run_study(
            cx,
            tiku,
            runner_cfg,
            selected_courses,
            cancel,
            move |ev| {
                let _ = emit_app.emit("app-event", ev);
            },
        )
        .await;

        *app_handle.state::<AppState>().running_cancel.lock().unwrap() = None;
    });

    Ok(())
}

#[tauri::command]
fn stop_study(state: tauri::State<'_, AppState>) -> Result<(), String> {
    let guard = state.running_cancel.lock().unwrap();
    if let Some(token) = guard.as_ref() {
        token.cancel();
        return Ok(());
    }
    Err("当前没有正在运行的任务".to_string())
}

#[tauri::command]
fn is_running(state: tauri::State<'_, AppState>) -> bool {
    state.running_cancel.lock().unwrap().is_some()
}

#[tauri::command]
async fn check_llm_connection(config: AppConfig) -> Result<bool, String> {
    let dir = std::env::temp_dir().join("chaoxing-rs");
    let tiku = TikuManager::from_config(&config.tiku, dir.join("cache.json"));
    if tiku.disabled {
        return Ok(false);
    }
    Ok(tiku.check_llm_connection().await)
}

pub fn run() {
    let _ = log::set_logger(&LOGGER);
    log::set_max_level(log::LevelFilter::Info);

    tauri::Builder::default()
        .setup(|app| {
            let _ = APP_HANDLE.set(app.handle().clone());
            // Store config.ini (including cookies) and cache.json in the runtime working directory
            // (falls back to the executable's directory if CWD cannot be queried).
            let work_dir = std::env::current_dir().unwrap_or_else(|_| {
                std::env::current_exe()
                    .ok()
                    .and_then(|p| p.parent().map(PathBuf::from))
                    .unwrap_or_else(|| PathBuf::from("."))
            });
            app.manage(AppState {
                default_config_path: work_dir.join("config.ini"),
                work_dir,
                cx: tokio::sync::Mutex::new(None),
                running_cancel: std::sync::Mutex::new(None),
            });
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            load_config,
            save_config,
            pick_config_file,
            login_and_get_courses,
            start_study,
            stop_study,
            is_running,
            check_llm_connection
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
