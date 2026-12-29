use crate::client::Chaoxing;
use crate::jobs::{live, read_doc, video, work};
use crate::models::{ChapterResult, Course, Job, JobInfo, Point, StudyResult};
use crate::notify::Notifier;
use crate::process;
use crate::tiku::TikuManager;
use serde::Serialize;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{Mutex, Notify};
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum AppEvent {
    Log {
        level: String,
        message: String,
    },
    ChapterStart {
        #[serde(rename = "pointId")]
        point_id: String,
        title: String,
        course: String,
        terminal: usize,
        total: usize,
    },
    ChapterDone {
        #[serde(rename = "pointId")]
        point_id: String,
        result: String,
        terminal: usize,
        total: usize,
        failed: usize,
    },
    JobStart {
        #[serde(rename = "pointId")]
        point_id: String,
        #[serde(rename = "jobType")]
        job_type: String,
        name: String,
    },
    JobDone {
        #[serde(rename = "pointId")]
        point_id: String,
        #[serde(rename = "jobType")]
        job_type: String,
        ok: bool,
    },
    LearningCount {
        course: String,
        count: i64,
        target: i64,
    },
    RunState {
        state: String,
        message: String,
    },
}

#[derive(Debug, Clone)]
pub struct RunnerConfig {
    pub speed: f64,
    pub jobs: usize,
    pub notopen_action: String,
    pub retry_interval: f64,
    pub auto_sign: bool,
    pub add_learning_count: bool,
    pub target_count: i64,
    pub work_redo_enabled: bool,
    pub work_max_retries: usize,
    pub query_delay: f64,
}

impl RunnerConfig {
    pub fn from_app_config(cfg: &crate::config::AppConfig) -> Self {
        Self {
            speed: cfg.common.speed.clamp(1.0, 2.0),
            jobs: cfg.common.jobs.max(1),
            notopen_action: cfg.common.notopen_action.clone(),
            retry_interval: cfg.common.retry_interval.max(0.0),
            auto_sign: cfg.common.auto_sign,
            add_learning_count: cfg.common.add_learning_count,
            target_count: cfg.common.target_count,
            work_redo_enabled: cfg.common.work_redo_enabled,
            work_max_retries: cfg.common.work_max_retries,
            query_delay: cfg
                .tiku
                .get("delay")
                .and_then(|s| s.parse::<f64>().ok())
                .unwrap_or(0.0),
        }
    }
}

pub async fn process_job(
    cx: &Chaoxing,
    tiku: &TikuManager,
    cfg: &RunnerConfig,
    course: &Course,
    job: &Job,
    job_info: &JobInfo,
    cancel: &CancellationToken,
) -> StudyResult {
    match job.kind.as_str() {
        "video" => {
            let r = video::study_video(cx, course, job, job_info, cfg.speed, "Video", cancel).await;
            if !r.is_success() && !cancel.is_cancelled() {
                log::warn!("任务 {} 非视频或播放异常，尝试按音频解码", job.jobid);
                return video::study_video(cx, course, job, job_info, cfg.speed, "Audio", cancel).await;
            }
            r
        }
        "document" => read_doc::study_document(cx, course, job).await,
        "workid" => {
            work::study_work(
                cx,
                tiku,
                cfg.query_delay,
                cfg.work_max_retries,
                cfg.work_redo_enabled,
                course,
                job,
                job_info,
                cancel,
            )
            .await
        }
        "read" => read_doc::study_read(cx, course, job, job_info).await,
        "live" => live::study_live(cx, course, job, job_info, cfg.speed, cancel).await,
        other => {
            log::warn!("未知任务类型 {other}，跳过");
            StudyResult::Error
        }
    }
}

pub async fn process_chapter<F>(
    cx: &Chaoxing,
    tiku: &TikuManager,
    cfg: &RunnerConfig,
    course: &Course,
    point: &Point,
    cancel: &CancellationToken,
    emit: &F,
) -> ChapterResult
where
    F: Fn(AppEvent) + Send + Sync,
{
    cx.limit_rate(0.5, 0.2).await;
    if cancel.is_cancelled() {
        return ChapterResult::Error;
    }
    let (jobs, job_info, not_open) = cx.get_job_list(course, point).await;
    if not_open {
        log::info!("章节未开放: {} [{}]", point.title, point.id);
        return ChapterResult::NotOpen;
    }
    if point.has_finished && jobs.is_empty() {
        return ChapterResult::Success;
    }

    let mut all_ok = true;
    for (idx, job) in jobs.iter().enumerate() {
        if cancel.is_cancelled() {
            return ChapterResult::Error;
        }
        let jname = if !job.name.is_empty() {
            job.name.clone()
        } else if !job.title.is_empty() {
            job.title.clone()
        } else {
            format!("{} #{}", job.kind, idx + 1)
        };
        emit(AppEvent::JobStart {
            point_id: point.id.clone(),
            job_type: job.kind.clone(),
            name: jname,
        });
        let res = process_job(cx, tiku, cfg, course, job, &job_info, cancel).await;
        if !res.is_success() {
            all_ok = false;
            log::warn!(
                "任务点失败: {} [{}] 类型={} jobid={} 结果={:?}",
                point.title,
                course.title,
                job.kind,
                job.jobid,
                res
            );
        }
        emit(AppEvent::JobDone {
            point_id: point.id.clone(),
            job_type: job.kind.clone(),
            ok: res.is_success(),
        });
    }
    if all_ok {
        ChapterResult::Success
    } else {
        ChapterResult::Error
    }
}

struct WorkItem {
    seq: usize,
    index: usize,
    point: Point,
    course: Course,
    tries: usize,
    ready_at: Instant,
}

struct SharedQueue {
    items: Vec<WorkItem>,
    terminal: usize,
    total: usize,
    failed: Vec<String>,
}

enum PopResult {
    Work(WorkItem, usize, usize),
    Sleep(Duration),
    Break,
}

async fn pop_work(shared: &Arc<(Mutex<SharedQueue>, Notify)>, cancelled: bool) -> PopResult {
    let mut guard = shared.0.lock().await;
    if guard.terminal >= guard.total || cancelled {
        return PopResult::Break;
    }
    let now = Instant::now();
    let mut best: Option<usize> = None;
    for (i, w) in guard.items.iter().enumerate() {
        if w.ready_at <= now {
            let better = match best {
                None => true,
                Some(b) => (w.index, w.seq) < (guard.items[b].index, guard.items[b].seq),
            };
            if better {
                best = Some(i);
            }
        }
    }
    if let Some(idx) = best {
        let w = guard.items.swap_remove(idx);
        let done_so_far = guard.terminal;
        PopResult::Work(w, done_so_far, guard.total)
    } else {
        let wait = guard
            .items
            .iter()
            .map(|w| w.ready_at.saturating_duration_since(now))
            .min()
            .unwrap_or(Duration::from_millis(400))
            .min(Duration::from_millis(500))
            .max(Duration::from_millis(10));
        PopResult::Sleep(wait)
    }
}

fn result_str(r: ChapterResult) -> &'static str {
    match r {
        ChapterResult::Success => "success",
        ChapterResult::Error => "error",
        ChapterResult::NotOpen => "not_open",
        ChapterResult::Pending => "pending",
    }
}

pub async fn run_study<F>(
    cx: Arc<Chaoxing>,
    tiku: Arc<TikuManager>,
    notifier: Arc<Notifier>,
    cfg: RunnerConfig,
    courses: Vec<Course>,
    cancel: CancellationToken,
    emit: F,
) where
    F: Fn(AppEvent) + Send + Sync + 'static,
{
    let emit = Arc::new(emit);
    emit(AppEvent::RunState {
        state: "running".to_string(),
        message: format!(
            "开始运行，{} 个课程班级任务，{} 个并发章节",
            courses.len(),
            cfg.jobs
        ),
    });

    let result = run_study_inner(&cx, &tiku, &notifier, &cfg, courses, &cancel, &emit).await;
    match result {
        Ok(()) => {
            if cancel.is_cancelled() {
                emit(AppEvent::RunState {
                    state: "stopped".to_string(),
                    message: "任务已被用户停止".to_string(),
                });
            } else {
                emit(AppEvent::RunState {
                    state: "finished".to_string(),
                    message: "所有课程学习任务已完成".to_string(),
                });
            }
        }
        Err(e) => {
            log::error!("运行出错: {e}");
            let msg = format!("chaoxing : 出现错误 Error: {e}");
            emit(AppEvent::RunState {
                state: "error".to_string(),
                message: e.to_string(),
            });
            let _ = notifier.send("", &msg).await;
        }
    }
}

fn emit_log<F>(emit: &Arc<F>, level: &str, message: &str)
where
    F: Fn(AppEvent) + Send + Sync,
{
    emit(AppEvent::Log {
        level: level.to_string(),
        message: message.to_string(),
    });
}

async fn run_study_inner<F>(
    cx: &Arc<Chaoxing>,
    tiku: &Arc<TikuManager>,
    notifier: &Arc<Notifier>,
    cfg: &RunnerConfig,
    courses: Vec<Course>,
    cancel: &CancellationToken,
    emit: &Arc<F>,
) -> anyhow::Result<()>
where
    F: Fn(AppEvent) + Send + Sync + 'static,
{
    if cfg.auto_sign {
        for course in &courses {
            if cancel.is_cancelled() {
                return Ok(());
            }
            emit_log(emit, "info", &format!("检查课程「{}」的进行中签到...", course.title));
            let n = process::sign_in_course(cx, course).await;
            emit_log(
                emit,
                "info",
                &format!("课程「{}」签到检查完成，成功处理 {} 项", course.title, n),
            );
        }
    }

    let mut items: Vec<WorkItem> = Vec::new();
    let mut seq = 0usize;
    for course in &courses {
        if cancel.is_cancelled() {
            return Ok(());
        }
        emit_log(emit, "info", &format!("获取课程章节列表: {}", course.title));
        let cp = cx.get_course_point(course).await?;
        for (i, point) in cp.points.into_iter().enumerate() {
            items.push(WorkItem {
                seq,
                index: i,
                point,
                course: course.clone(),
                tries: 0,
                ready_at: Instant::now(),
            });
            seq += 1;
        }
    }

    let total = items.len();
    emit_log(
        emit,
        "info",
        &format!("章节任务总数: {total}，启动 {} 个并发 worker", cfg.jobs),
    );

    let shared = Arc::new((
        Mutex::new(SharedQueue {
            items,
            terminal: 0,
            total,
            failed: Vec::new(),
        }),
        Notify::new(),
    ));

    let mut join_set = tokio::task::JoinSet::new();
    for _ in 0..cfg.jobs.max(1) {
        let shared = shared.clone();
        let cx = cx.clone();
        let tiku = tiku.clone();
        let cfg = cfg.clone();
        let cancel = cancel.clone();
        let emit = emit.clone();
        join_set.spawn(async move {
            loop {
                let (mut w, d, t) = match pop_work(&shared, cancel.is_cancelled()).await {
                    PopResult::Work(w, d, t) => (w, d, t),
                    PopResult::Sleep(dur) => {
                        tokio::select! {
                            _ = tokio::time::sleep(dur) => {},
                            _ = shared.1.notified() => {},
                            _ = cancel.cancelled() => break,
                        }
                        continue;
                    }
                    PopResult::Break => break,
                };

                let point_id = w.point.id.clone();
                emit(AppEvent::ChapterStart {
                    point_id: point_id.clone(),
                    title: w.point.title.clone(),
                    course: w.course.title.clone(),
                    terminal: d,
                    total: t,
                });

                let res = process_chapter(
                    &cx, &tiku, &cfg, &w.course, &w.point, &cancel, emit.as_ref(),
                )
                .await;

                let (terminal, total_n, failed_n) = {
                    let mut guard = shared.0.lock().await;
                    let is_terminal = match res {
                        ChapterResult::Success => true,
                        ChapterResult::NotOpen if cfg.notopen_action == "continue" => true,
                        _ => false,
                    };
                    if is_terminal {
                        guard.terminal += 1;
                    } else if res == ChapterResult::NotOpen || res == ChapterResult::Error {
                        w.tries += 1;
                        if w.tries >= 5 {
                            guard.terminal += 1;
                            if res == ChapterResult::Error {
                                guard.failed.push(format!("{} / {}", w.course.title, w.point.title));
                            }
                            log::warn!(
                                "章节 {} [{}] 重试耗尽（结果 {:?}），放弃",
                                w.point.title,
                                w.point.id,
                                res
                            );
                        } else {
                            w.ready_at = Instant::now()
                                + Duration::from_secs_f64(cfg.retry_interval.max(0.0));
                            guard.items.push(w);
                        }
                    } else {
                        guard.terminal += 1;
                        guard.failed.push(format!("{} / {}", w.course.title, w.point.title));
                    }
                    (guard.terminal, guard.total, guard.failed.len())
                };
                shared.1.notify_waiters();

                emit(AppEvent::ChapterDone {
                    point_id,
                    result: result_str(res).to_string(),
                    terminal,
                    total: total_n,
                    failed: failed_n,
                });
            }
        });
    }

    while let Some(res) = join_set.join_next().await {
        if let Err(e) = res {
            log::error!("worker 异常退出: {e}");
        }
    }

    let failed_snapshot = shared.0.lock().await.failed.clone();
    if cancel.is_cancelled() {
        emit_log(emit, "warn", "用户取消了任务，跳过后续学习次数与完成通知");
        return Ok(());
    }

    emit_log(
        emit,
        "info",
        &format!(
            "所有课程学习任务已完成（失败 {} 个章节）{}",
            failed_snapshot.len(),
            if failed_snapshot.is_empty() {
                String::new()
            } else {
                format!(": {}", failed_snapshot.join("; "))
            }
        ),
    );
    let _ = notifier
        .send("", "chaoxing : 所有课程学习任务已完成")
        .await;

    if cfg.add_learning_count {
        for course in &courses {
            if cancel.is_cancelled() {
                return Ok(());
            }
            emit_log(emit, "info", &format!("开始增加「{}」章节学习次数...", course.title));
            if let Ok(cp) = cx.get_course_point(course).await {
                let target = cfg.target_count;
                // Run count increments; progress reported via logs inside process module
                let res = process::increase_chapter_learning_count(
                    cx, course, &cp.points, target, cancel,
                )
                .await;
                match res {
                    Ok(count) => {
                        emit(AppEvent::LearningCount {
                            course: course.title.clone(),
                            count,
                            target,
                        });
                    }
                    Err(e) => log::warn!("课程 {} 学习次数增加异常: {e}", course.title),
                }
            }
        }
        if !cancel.is_cancelled() {
            let _ = notifier
                .send("", "chaoxing : 所有课程章节学习次数增加完成")
                .await;
        }
    }
    Ok(())
}
