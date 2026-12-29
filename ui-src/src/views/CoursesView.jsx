import React from 'react';
import {
  Search, X, RefreshCw, BookOpen, Play, Square,
  LoaderCircle, CheckCircle2, Clock3, CircleAlert, CircleDashed, Trash2,
} from 'lucide-react';
import { AppCheckbox, Tip, Num } from '../components.jsx';

export function courseKey(c) {
  return `${c.courseId}|${c.clazzId}`;
}

const STAGGER_DELAYS = [0, 32, 58, 78, 92, 104];

const STATUS_META = {
  running: { label: '执行中', cls: 'badge-running', icon: <LoaderCircle size={11} strokeWidth={2.2} className="spinner" /> },
  success: { label: '已完成', cls: 'badge-success', icon: <CheckCircle2 size={11} strokeWidth={2.2} /> },
  error: { label: '失败', cls: 'badge-error', icon: <CircleAlert size={11} strokeWidth={2.2} /> },
  not_open: { label: '未开放', cls: 'badge-not_open', icon: <Clock3 size={11} strokeWidth={2.2} /> },
};

function StatusBadge({ status }) {
  const m = STATUS_META[status] || { label: status, cls: 'badge-running', icon: <CircleDashed size={11} /> };
  return (
    <span className={`badge ${m.cls}`}>
      {m.icon}
      {m.label}
    </span>
  );
}

export default function CoursesView({
  courses, selectedKeys, onToggleCourse, onSelectFiltered, onClearSelected,
  onLogin, onStop, loggedIn, running, loadingCourses,
  terminal, total, failed, progressCountText, runMessage, activeJobText,
  chapterList, logs, onClearLogs,
}) {
  const [query, setQuery] = React.useState('');
  const [filter, setFilter] = React.useState('all');
  const [logFilter, setLogFilter] = React.useState('all');
  const [autoScroll, setAutoScroll] = React.useState(true);
  const [animateRows, setAnimateRows] = React.useState(false);

  const firstCoursesLoad = React.useRef(false);
  const prevCoursesLen = React.useRef(0);
  React.useEffect(() => {
    if (!firstCoursesLoad.current && prevCoursesLen.current === 0 && courses.length > 0) {
      firstCoursesLoad.current = true;
      setAnimateRows(true);
      const t = setTimeout(() => setAnimateRows(false), 420);
      prevCoursesLen.current = courses.length;
      return () => clearTimeout(t);
    }
    prevCoursesLen.current = courses.length;
  }, [courses.length]);

  const filtered = React.useMemo(() => {
    const q = query.trim().toLowerCase();
    return courses.filter((c) => {
      if (filter === 'selected' && !selectedKeys.has(courseKey(c))) return false;
      if (!q) return true;
      return (
        (c.title || '').toLowerCase().includes(q) ||
        (c.teacher || '').toLowerCase().includes(q) ||
        (c.courseId || '').toLowerCase().includes(q) ||
        (c.desc || '').toLowerCase().includes(q)
      );
    });
  }, [courses, query, filter, selectedKeys]);

  const selectedInFilter = filtered.filter((c) => selectedKeys.has(courseKey(c))).length;
  const allSelected = filtered.length > 0 && selectedInFilter === filtered.length;
  const someSelected = selectedInFilter > 0 && !allSelected;

  const progressRatio = total > 0 ? Math.min(1, terminal / total) : 0;

  const consoleRef = React.useRef(null);
  const visibleLogs = React.useMemo(() => {
    const arr = logFilter === 'warn' ? logs.filter((l) => l.level !== 'info') : logs;
    return arr.slice(-450);
  }, [logs, logFilter]);

  React.useEffect(() => {
    if (autoScroll && consoleRef.current) {
      consoleRef.current.scrollTop = consoleRef.current.scrollHeight;
    }
  }, [visibleLogs.length, autoScroll, logFilter]);

  return (
    <div className="page-content" style={{ paddingBottom: 22 }}>
      {/* Unified status strip */}
      <div className="status-strip">
        <div className="metric">
          <div className="metric-top">
            <span>课程任务</span>
          </div>
          <div className="metric-value">
            <Num value={courses.length} />
            <span className="metric-unit">个条目</span>
          </div>
          <div className="metric-sub">已选 {selectedKeys.size} 个班级任务</div>
        </div>

        <div className="metric">
          <div className="metric-top">
            <span>章节进度</span>
            {total > 0 && <span className="metric-pill num">{Math.round(progressRatio * 100)}%</span>}
          </div>
          <div className="metric-value num">
            {terminal} <span className="metric-unit">/ {total || '—'}</span>
          </div>
          <div className="progress-track" role="progressbar" aria-valuenow={Math.round(progressRatio * 100)} aria-valuemin={0} aria-valuemax={100}>
            <div className="progress-fill" style={{ transform: `scaleX(${progressRatio})` }} />
          </div>
        </div>

        <div className="metric">
          <div className="metric-top">
            <span>任务点完成</span>
          </div>
          <div className="metric-value num" style={{ fontSize: 20 }}>
            {progressCountText || '—'}
          </div>
          <div className="metric-sub" title={activeJobText || ''}>
            {activeJobText || '当前没有执行中的任务点'}
          </div>
        </div>

        <div className="metric">
          <div className="metric-top">
            <span>运行状态</span>
          </div>
          <div className={`metric-value num ${failed > 0 ? 'danger' : ''}`}>
            <Num value={failed} />
            <span className="metric-unit">个失败</span>
          </div>
          <div className="metric-sub" title={runMessage}>{runMessage}</div>
        </div>
      </div>

      {/* Split workbench */}
      <div className="split-surface">
        <div className="pane pane-left">
          <div className="pane-head">
            <div className="pane-title-row">
              <span className="pane-title">
                课程列表
                {courses.length > 0 && <span className="count-chip">{courses.length}</span>}
              </span>
              <div className="inline-actions" style={{ alignItems: 'center', gap: 6 }}>
                <button className="btn" onClick={onLogin} disabled={loadingCourses || running}>
                  {loadingCourses ? <LoaderCircle size={13} className="spinner" /> : <RefreshCw size={13} strokeWidth={1.9} />}
                  {courses.length > 0 ? '重新拉取' : '登录并拉取课程'}
                </button>
              </div>
            </div>

            <div className="search-wrap">
              <span className="search-icon"><Search size={14} strokeWidth={1.8} /></span>
              <input
                type="text"
                className="search-input"
                placeholder="搜索课程名称、教师或课程 ID"
                value={query}
                onChange={(e) => setQuery(e.target.value)}
                aria-label="搜索课程"
              />
              {query && (
                <button className="search-clear" onClick={() => setQuery('')} aria-label="清空搜索">
                  <X size={13} strokeWidth={2.2} />
                </button>
              )}
            </div>

            <div className="search-meta-row">
              <div className="seg-mini" role="group" aria-label="课程过滤">
                <button aria-pressed={filter === 'all'} onClick={() => setFilter('all')}>全部</button>
                <button aria-pressed={filter === 'selected'} onClick={() => setFilter('selected')}>
                  已选{selectedKeys.size > 0 ? ` ${selectedKeys.size}` : ''}
                </button>
              </div>
              <div className="inline-actions">
                {filtered.length > 0 && (
                  <>
                    <button className="link-btn" onClick={() => onSelectFiltered(filtered, true)}>全选筛选</button>
                    <button className="link-btn" onClick={() => onSelectFiltered(filtered, false)}>取消筛选</button>
                  </>
                )}
                {selectedKeys.size > 0 && (
                  <button className="link-btn" onClick={onClearSelected}>清空已选</button>
                )}
              </div>
            </div>
          </div>

          <div className="list-scroll">
            {filtered.length === 0 ? (
              <div className="empty-state">
                <div className="empty-icon">
                  <BookOpen size={21} strokeWidth={1.6} />
                </div>
                <div className="empty-title">
                  {courses.length === 0 ? '尚未加载课程' : '没有匹配的课程'}
                </div>
                <p className="empty-desc">
                  {courses.length === 0
                    ? '请先在「通用设置」填写手机号与密码（或开启 Cookie 登录），然后拉取你的课程列表。'
                    : '换个关键词试试，或切换回「全部」查看所有课程。'}
                </p>
                {courses.length === 0 && (
                  <button className="btn btn-accent btn-lg" onClick={onLogin} disabled={loadingCourses}>
                    {loadingCourses ? <LoaderCircle size={14} className="spinner" /> : <RefreshCw size={14} strokeWidth={2} />}
                    {loadingCourses ? '正在登录…' : '登录并获取课程'}
                  </button>
                )}
              </div>
            ) : (
              filtered.map((c, i) => {
                const key = courseKey(c);
                const checked = selectedKeys.has(key);
                const enterStyle = animateRows
                  ? { '--row-delay': `${STAGGER_DELAYS[Math.min(i, STAGGER_DELAYS.length - 1)]}ms` }
                  : undefined;
                return (
                  <div
                    key={key}
                    role="checkbox"
                    aria-checked={checked}
                    tabIndex={0}
                    onClick={() => onToggleCourse(c)}
                    onKeyDown={(e) => {
                      if (e.key === ' ' || e.key === 'Enter') {
                        e.preventDefault();
                        onToggleCourse(c);
                      }
                    }}
                    className={`course-row${animateRows && i < 12 ? ' row-enter' : ''}`}
                    data-checked={checked}
                    style={enterStyle}
                  >
                    <span
                      onClick={(e) => e.stopPropagation()}
                      onKeyDown={(e) => e.stopPropagation()}
                      style={{ display: 'inline-flex' }}
                    >
                      <AppCheckbox
                        checked={checked}
                        label={`选择 ${c.title}`}
                        onChange={() => onToggleCourse(c)}
                      />
                    </span>
                    <div className="course-text">
                      <div className="course-title">{c.title || '未命名课程'}</div>
                      <div className="course-meta">
                        {[c.teacher, c.desc, `ID ${c.courseId}`].filter(Boolean).join('  ·  ')}
                      </div>
                    </div>
                  </div>
                );
              })
            )}
          </div>
        </div>

        <div className="pane">
          <div className="chapter-section">
            <div className="chapter-head">
              <span className="pane-title">章节执行状态</span>
              {running && (
                <button className="btn btn-danger-soft" onClick={onStop} style={{ height: 26, fontSize: 11.5 }}>
                  <Square size={11} strokeWidth={2.2} />
                  停止运行
                </button>
              )}
            </div>
            <div className="chapter-list">
              {chapterList.length === 0 ? (
                <div style={{ padding: '26px 14px', textAlign: 'center', color: 'var(--text-tertiary)', fontSize: 12 }}>
                  {running ? '正在初始化章节任务…' : '点击「开始学习」后，这里会实时显示每个章节的进度与状态。'}
                </div>
              ) : (
                chapterList.map((ch) => (
                  <div key={ch.pointId} className={`chapter-item${ch.status === 'running' ? ' is-active' : ''}`}>
                    <div style={{ minWidth: 0 }}>
                      <div className="chapter-name">{ch.title}</div>
                      <div className="chapter-course">{ch.course}</div>
                    </div>
                    <StatusBadge status={ch.status} />
                  </div>
                ))
              )}
            </div>
          </div>

          <div className="console-section">
            <div className="console-toolbar">
              <span className="pane-title">运行日志</span>
              <div className="console-controls">
                <div className="seg-mini" role="group" aria-label="日志过滤">
                  <button aria-pressed={logFilter === 'all'} onClick={() => setLogFilter('all')}>全部</button>
                  <button aria-pressed={logFilter === 'warn'} onClick={() => setLogFilter('warn')}>警告与错误</button>
                </div>
                <button
                  className="auto-scroll-toggle"
                  onClick={() => setAutoScroll((v) => !v)}
                  role="switch"
                  aria-checked={autoScroll}
                >
                  <span className="status-dot" style={{ background: autoScroll ? 'var(--accent)' : undefined }} />
                  自动滚动
                </button>
                <Tip label="清空日志">
                  <button className="icon-btn-ghost" onClick={onClearLogs} aria-label="清空日志">
                    <Trash2 size={14} strokeWidth={1.8} />
                  </button>
                </Tip>
              </div>
            </div>
            <div className="console-box" ref={consoleRef}>
              {visibleLogs.length === 0 ? (
                <div className="console-empty">暂无{logFilter === 'warn' ? '警告或错误' : ''}日志。</div>
              ) : (
                visibleLogs.map((l) => (
                  <div key={l.id} className={`log-line ${l.level}`}>
                    <span className="log-time">{l.time}</span>
                    <span className={`log-level ${l.level}`}>
                      {l.level === 'error' ? 'ERR' : l.level === 'info' ? 'INF' : 'WRN'}
                    </span>
                    <span className="log-msg">{l.message}</span>
                  </div>
                ))
              )}
            </div>
          </div>
        </div>
      </div>
    </div>
  );
}
