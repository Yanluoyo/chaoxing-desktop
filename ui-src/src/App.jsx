import React from 'react';
import { flushSync } from 'react-dom';
import { Tabs, Tooltip } from '@base-ui/react';
import { Toaster, toast } from 'sonner';
import {
  BookOpen, Sparkles, SlidersHorizontal, Bell,
  FolderOpen, Save, Download, Play, Square, Sun, Moon,
  CircleCheck, CircleX, Info, TriangleAlert, FileCog,
} from 'lucide-react';

import { invoke, onAppEvent } from './tauri.js';
import { Tip } from './components.jsx';
import CoursesView, { courseKey } from './views/CoursesView.jsx';
import TikuView from './views/TikuView.jsx';
import CommonView from './views/CommonView.jsx';
import NotifyView from './views/NotifyView.jsx';

const PAGE_META = {
  courses: {
    title: '课程任务',
    sub: '选择要学习的课程，实时查看章节进度与运行日志',
  },
  tiku: {
    title: '题库与答题',
    sub: '配置 OpenAI 兼容 AI 接口、模型参数与答案提交策略',
  },
  common: {
    title: '通用设置',
    sub: '登录方式、视频倍速、并发数量与签到学习次数',
  },
  notify: {
    title: '外部通知',
    sub: '学习任务完成或出现异常时推送到你的设备',
  },
};

function basename(p) {
  if (!p) return '默认配置';
  const parts = String(p).split(/[\\/]/);
  return parts[parts.length - 1] || p;
}

function timeStr() {
  const d = new Date();
  return [d.getHours(), d.getMinutes(), d.getSeconds()].map((n) => String(n).padStart(2, '0')).join(':');
}

export default function App() {
  const [tab, setTab] = React.useState('courses');
  const [theme, setTheme] = React.useState(() => localStorage.getItem('chaoxing-theme') || 'light');
  const [config, setConfig] = React.useState(null);
  const [configPath, setConfigPath] = React.useState('');

  const [courses, setCourses] = React.useState([]);
  const [selectedMap, setSelectedMap] = React.useState({});
  const [loggedIn, setLoggedIn] = React.useState(false);
  const [loadingCourses, setLoadingCourses] = React.useState(false);

  const [running, setRunning] = React.useState(false);
  const [runMessage, setRunMessage] = React.useState('空闲 · 等待开始');
  const [terminal, setTerminal] = React.useState(0);
  const [total, setTotal] = React.useState(0);
  const [failed, setFailed] = React.useState(0);
  const [jobsDone, setJobsDone] = React.useState(0);
  const [jobsTotal, setJobsTotal] = React.useState(0);
  const [activeJobText, setActiveJobText] = React.useState('');

  const [chapters, setChapters] = React.useState(() => new Map());
  const [logs, setLogs] = React.useState([]);

  const [testingLlm, setTestingLlm] = React.useState(false);
  const [testingNotify, setTestingNotify] = React.useState(false);

  const logIdRef = React.useRef(0);
  const prevRunState = React.useRef('idle');
  const configRef = React.useRef(null);
  configRef.current = config;

  const pushLog = React.useCallback((level, message) => {
    const normLevel = level === 'warning' ? 'warn' : level;
    setLogs((prev) => {
      const next = [...prev, { id: ++logIdRef.current, level: normLevel, message: String(message), time: timeStr() }];
      return next.length > 600 ? next.slice(next.length - 600) : next;
    });
  }, []);

  const pageScrollRef = React.useRef(null);

  React.useEffect(() => {
    document.documentElement.dataset.theme = theme;
    localStorage.setItem('chaoxing-theme', theme);
  }, [theme]);

  const themeRef = React.useRef(theme);
  themeRef.current = theme;

  const handleThemeChange = React.useCallback((next, e) => {
    if (next === themeRef.current) return;
    themeRef.current = next;

    const commit = () => {
      flushSync(() => {
        setTheme(next);
      });
      document.documentElement.dataset.theme = next;
      localStorage.setItem('chaoxing-theme', next);
    };

    if (typeof document.startViewTransition !== 'function') {
      commit();
      return;
    }

    const btn = e?.currentTarget?.getBoundingClientRect?.();
    const rawX = e?.clientX || 0;
    const rawY = e?.clientY || 0;
    const x = rawX > 0 ? rawX : (btn ? btn.left + btn.width / 2 : window.innerWidth - 90);
    const y = rawY > 0 ? rawY : (btn ? btn.top + btn.height / 2 : window.innerHeight - 30);
    const reduced = window.matchMedia('(prefers-reduced-motion: reduce)').matches;

    const styleEl = document.createElement('style');
    if (!reduced) {
      const radius = Math.hypot(
        Math.max(x, window.innerWidth - x),
        Math.max(y, window.innerHeight - y),
      );
      // Spatial morph across viewport: moving/morphing -> --ease-in-out (cubic-bezier(0.77,0,0.175,1)), 400ms
      styleEl.textContent = `
        @keyframes cxVtReveal {
          from { clip-path: circle(0px at ${x.toFixed(1)}px ${y.toFixed(1)}px); }
          to { clip-path: circle(${radius.toFixed(1)}px at ${x.toFixed(1)}px ${y.toFixed(1)}px); }
        }
        ::view-transition-new(root) {
          animation: cxVtReveal 400ms cubic-bezier(0.77, 0, 0.175, 1) both;
        }
      `;
      document.head.appendChild(styleEl);
    }

    try {
      const vt = document.startViewTransition(() => {
        commit();
      });
      vt.finished
        .catch(() => {})
        .finally(() => {
          styleEl.remove();
        });
    } catch {
      styleEl.remove();
      commit();
    }
  }, []);

  React.useEffect(() => {
    if (pageScrollRef.current) pageScrollRef.current.scrollTop = 0;
  }, [tab]);

  React.useEffect(() => {
    let disposed = false;
    let unlistenFn = null;

    onAppEvent((ev) => {
      if (disposed || !ev) return;
      switch (ev.type) {
        case 'log':
          pushLog(ev.level || 'info', ev.message || '');
          break;
        case 'chapterStart':
          setActiveJobText(`正在准备：${ev.title}`);
          setChapters((prev) => {
            const next = new Map(prev);
            next.set(ev.pointId, { pointId: ev.pointId, title: ev.title, course: ev.course, status: 'running' });
            return next;
          });
          if (ev.total > 0) setTotal(ev.total);
          if (typeof ev.terminal === 'number') setTerminal(ev.terminal);
          break;
        case 'chapterDone': {
          setChapters((prev) => {
            const next = new Map(prev);
            const old = next.get(ev.pointId);
            if (old) next.set(ev.pointId, { ...old, status: ev.result });
            return next;
          });
          if (typeof ev.terminal === 'number') setTerminal(ev.terminal);
          if (typeof ev.total === 'number') setTotal(ev.total);
          if (typeof ev.failed === 'number') setFailed(ev.failed);
          break;
        }
        case 'jobStart':
          setActiveJobText(`${ev.jobType} · ${ev.name}`);
          break;
        case 'jobDone':
          setJobsDone((n) => n + 1);
          setJobsTotal((n) => n + 1);
          break;
        case 'learningCount':
          pushLog('info', `课程「${ev.course}」学习次数已达 ${ev.count}/${ev.target}`);
          break;
        case 'runState': {
          const s = ev.state;
          setRunning(s === 'running');
          setRunMessage(
            s === 'running' ? '正在运行…'
              : s === 'finished' ? '全部课程已完成'
              : s === 'stopped' ? '已被手动停止'
              : s === 'error' ? '运行中出现错误' : ev.message || s,
          );
          if (prevRunState.current !== s) {
            if (s === 'finished') toast.success('所有课程学习任务已完成');
            if (s === 'error') toast.error('运行出错', { description: ev.message });
            if (s === 'stopped' && prevRunState.current === 'running') toast('已停止学习任务');
            prevRunState.current = s;
          }
          break;
        }
        default:
          break;
      }
    }).then((fn) => {
      unlistenFn = fn;
    });

    invoke('load_config', { path: null })
      .then((res) => {
        if (disposed) return;
        setConfig(res.config);
        setConfigPath(res.path);
      })
      .catch((err) => {
        toast.error('读取配置失败', { description: String(err) });
      });

    return () => {
      disposed = true;
      if (typeof unlistenFn === 'function') unlistenFn();
    };
  }, [pushLog]);

  const setCommon = React.useCallback((key, val) => {
    setConfig((prev) => ({ ...prev, common: { ...prev.common, [key]: val } }));
  }, []);

  const setTiku = React.useCallback((key, val) => {
    setConfig((prev) => ({ ...prev, tiku: { ...prev.tiku, [key]: val } }));
  }, []);

  const setNotify = React.useCallback((key, val) => {
    setConfig((prev) => ({ ...prev, notification: { ...prev.notification, [key]: val } }));
  }, []);

  const handleImportConfig = async () => {
    try {
      const picked = await invoke('pick_config_file', { save: false, currentPath: configPath });
      if (!picked) return;
      const res = await invoke('load_config', { path: picked });
      setConfig(res.config);
      setConfigPath(res.path);
      toast.success('已导入配置文件', { description: basename(res.path) });
    } catch (err) {
      toast.error('导入配置失败', { description: String(err) });
    }
  };

  const buildPayload = () => {
    const payload = structuredClone(config);
    if (Object.keys(selectedMap).length > 0) {
      const ids = Array.from(new Set(Object.values(selectedMap).map((c) => String(c.courseId))));
      payload.common.course_list = ids;
      payload.common.course_list_raw = ids.join(',');
    }
    return payload;
  };

  const handleSaveConfig = async (saveAs = false) => {
    try {
      let target = null;
      if (saveAs) {
        target = await invoke('pick_config_file', { save: true, currentPath: configPath });
        if (!target) return;
      }
      const p = invoke('save_config', { config: buildPayload(), path: target });
      toast.promise(p, {
        loading: '正在保存配置…',
        success: (savedPath) => {
          setConfigPath(savedPath);
          return `已保存到 ${basename(savedPath)}`;
        },
        error: (err) => `保存失败：${err}`,
      });
      await p;
    } catch (err) {
      if (err) toast.error('保存配置失败', { description: String(err) });
    }
  };

  const handleLogin = async () => {
    const common = config.common;
    if (!common.use_cookies && (!common.username || !common.password)) {
      toast.warning('请先填写超星账号与密码', {
        description: '或开启 Cookie 免密登录',
        action: { label: '去设置', onClick: () => setTab('common') },
      });
      return;
    }
    setLoadingCourses(true);
    const p = invoke('login_and_get_courses', { config }).finally(() => setLoadingCourses(false));
    toast.promise(p, {
      loading: '正在登录并拉取课程…',
      success: (list) => `登录成功，共 ${list.length} 个课程条目`,
      error: (err) => `登录失败：${err}`,
    });
    try {
      const list = await p;
      setCourses(list);
      setLoggedIn(true);
      setSelectedMap((prevMap) => {
        const next = {};
        const wanted = new Set((common.course_list || []).map(String));
        for (const c of list) {
          const k = courseKey(c);
          if (prevMap[k] || (prevMapSize(prevMap) === 0 && wanted.has(String(c.courseId)))) {
            next[k] = c;
          }
        }
        if (Object.keys(next).length === 0 && prevMapSize(prevMap) === 0 && wanted.size === 0) {
          // Default: select all courses on first fetch, mirroring Python's empty course_list behavior
          for (const c of list) next[courseKey(c)] = c;
        }
        return next;
      });
    } catch {
      // Already surfaced via toast.promise
    }
  };

  const handleStart = async () => {
    const selectedCourses = Object.values(selectedMap);
    if (selectedCourses.length === 0) {
      toast.warning('请先勾选至少一门要学习的课程');
      return;
    }
    try {
      setChapters(new Map());
      setTerminal(0);
      setTotal(0);
      setFailed(0);
      setJobsDone(0);
      setJobsTotal(0);
      setActiveJobText('初始化任务队列…');
      await invoke('start_study', { config: buildPayload(), selectedCourses });
      setRunning(true);
      setRunMessage('正在运行…');
    } catch (err) {
      toast.error('无法开始学习', { description: String(err) });
    }
  };

  const handleStop = async () => {
    try {
      await invoke('stop_study', {});
      setRunMessage('正在停止当前任务…');
    } catch (err) {
      toast.error('停止失败', { description: String(err) });
    }
  };

  const handleTestLlm = async () => {
    setTestingLlm(true);
    const p = invoke('check_llm_connection', { config }).finally(() => setTestingLlm(false));
    toast.promise(p, {
      loading: '正在测试大模型连接…',
      success: (ok) => (ok ? '大模型连接正常' : '连接未通过：请检查接口地址、Key 和模型名称是否填写正确'),
      error: (err) => `测试出错：${err}`,
    });
  };

  const handleTestNotify = async () => {
    if (!config.notification.url) {
      toast.warning('请先填写推送 URL');
      return;
    }
    setTestingNotify(true);
    try {
      const ok = await invoke('test_notification', { config });
      if (ok) toast.success('测试通知已发送');
      else toast.error('推送返回失败，请查看运行日志');
    } catch (err) {
      toast.error('推送异常', { description: String(err) });
    } finally {
      setTestingNotify(false);
    }
  };

  const selectedSet = React.useMemo(() => new Set(Object.keys(selectedMap)), [selectedMap]);
  const chapterList = React.useMemo(() => Array.from(chapters.values()).reverse(), [chapters]);
  const meta = PAGE_META[tab];

  return (
    <Tooltip.Provider delay={380} closeDelay={0}>
      <div className="app-shell">
        <Tabs.Root
          value={tab}
          onValueChange={(v) => setTab(String(v))}
          orientation="vertical"
          style={{ display: 'contents' }}
        >
          <aside className="sidebar">
            <div className="brand">
              <div className="brand-mark">超</div>
              <div>
                <div className="brand-title">超星助手</div>
                <div className="brand-sub">学习通任务工作台</div>
              </div>
            </div>

            <div className="nav-label">工作台</div>
            <Tabs.List className="nav-list" aria-label="功能导航">
              <Tabs.Indicator className="nav-indicator" renderBeforeHydration />
              <Tabs.Tab value="courses" className="nav-item">
                <BookOpen size={15.5} strokeWidth={1.8} />
                课程任务
                {selectedSet.size > 0 && <span className="nav-item-badge">{selectedSet.size}</span>}
              </Tabs.Tab>
              <Tabs.Tab value="tiku" className="nav-item">
                <Sparkles size={15.5} strokeWidth={1.8} />
                题库与答题
              </Tabs.Tab>
              <Tabs.Tab value="common" className="nav-item">
                <SlidersHorizontal size={15.5} strokeWidth={1.8} />
                通用设置
              </Tabs.Tab>
              <Tabs.Tab value="notify" className="nav-item">
                <Bell size={15.5} strokeWidth={1.8} />
                外部通知
              </Tabs.Tab>
            </Tabs.List>

            <div className="sidebar-footer">
              <div className="status-inset">
                <div className="status-line">
                  <span>登录状态</span>
                  <span className="status-value">
                    <span className={`status-dot ${loggedIn ? 'ok' : ''}`} />
                    {loggedIn ? '已登录' : '未登录'}
                  </span>
                </div>
                <div className="status-line">
                  <span>运行状态</span>
                  <span className="status-value">
                    <span className={`status-dot ${running ? 'running' : prevRunState.current === 'error' ? 'err' : ''}`} />
                    {running ? '运行中' : '空闲'}
                  </span>
                </div>
              </div>

              <div className="theme-seg" role="group" aria-label="外观主题">
                <button
                  className="theme-seg-btn"
                  data-active={theme === 'light'}
                  onClick={(e) => handleThemeChange('light', e)}
                  aria-pressed={theme === 'light'}
                >
                  <Sun size={12} strokeWidth={1.9} />
                  浅色
                </button>
                <button
                  className="theme-seg-btn"
                  data-active={theme === 'dark'}
                  onClick={(e) => handleThemeChange('dark', e)}
                  aria-pressed={theme === 'dark'}
                >
                  <Moon size={12} strokeWidth={1.9} />
                  深色
                </button>
              </div>
            </div>
          </aside>

          <div className="workspace">
            <header className="topbar">
              <div className="topbar-heading">
                <h1 className="page-title">{meta.title}</h1>
                <p className="page-subtitle">{meta.sub}</p>
              </div>
              <div className="topbar-actions">
                <Tip label={configPath ? `当前配置：${configPath}` : '当前配置路径'} side="bottom">
                  <span className="cfg-file-tag" style={{
                    display: 'inline-flex', alignItems: 'center', gap: 6,
                    fontSize: 11.5, color: 'var(--text-tertiary)', marginRight: 2,
                    maxWidth: 170, overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap',
                  }}>
                    <FileCog size={13} strokeWidth={1.7} />
                    {basename(configPath)}
                  </span>
                </Tip>
                <Tip label="从本地导入 Python 兼容的 config.ini">
                  <button className="btn btn-icon" onClick={handleImportConfig} aria-label="导入配置">
                    <FolderOpen size={14} strokeWidth={1.8} />
                  </button>
                </Tip>
                <Tip label="将当前配置另存为新的 config.ini">
                  <button className="btn btn-icon" onClick={() => handleSaveConfig(true)} disabled={!config} aria-label="另存配置">
                    <Download size={14} strokeWidth={1.8} />
                  </button>
                </Tip>
                <button className="btn" onClick={() => handleSaveConfig(false)} disabled={!config}>
                  <Save size={13} strokeWidth={1.8} />
                  保存配置
                </button>

                <span className="action-divider" />

                <div style={{ minWidth: 98, display: 'flex', justifyContent: 'flex-end' }}>
                  {running ? (
                    <button className="btn btn-danger-soft" onClick={handleStop} style={{ width: '100%' }}>
                      <Square size={12} strokeWidth={2.2} />
                      停止运行
                    </button>
                  ) : (
                    <button
                      className="btn btn-accent"
                      onClick={handleStart}
                      disabled={!config || selectedSet.size === 0}
                      style={{ width: '100%' }}
                    >
                      <Play size={12} strokeWidth={2.2} />
                      开始学习
                    </button>
                  )}
                </div>
              </div>
            </header>

            <div className="page-scroll" ref={pageScrollRef}>
              {tab === 'courses' && (
                <div className="panel-fade">
                  <CoursesView
                    courses={courses}
                    selectedKeys={selectedSet}
                    onToggleCourse={(c) => {
                      const k = courseKey(c);
                      setSelectedMap((prev) => {
                        const next = { ...prev };
                        if (next[k]) delete next[k];
                        else next[k] = c;
                        return next;
                      });
                    }}
                    onSelectFiltered={(filtered, sel) => {
                      setSelectedMap((prev) => {
                        const next = { ...prev };
                        for (const c of filtered) {
                          if (sel) next[courseKey(c)] = c;
                          else delete next[courseKey(c)];
                        }
                        return next;
                      });
                    }}
                    onClearSelected={() => setSelectedMap({})}
                    onLogin={handleLogin}
                    onStop={handleStop}
                    loggedIn={loggedIn}
                    running={running}
                    loadingCourses={loadingCourses}
                    terminal={terminal}
                    total={total}
                    failed={failed}
                    progressCountText={jobsTotal > 0 ? `${jobsDone} / ${jobsTotal}` : '—'}
                    runMessage={runMessage}
                    activeJobText={activeJobText}
                    chapterList={chapterList}
                    logs={logs}
                    onClearLogs={() => setLogs([])}
                  />
                </div>
              )}

              {tab === 'tiku' && config && (
                <div className="panel-fade">
                  <TikuView
                    config={config}
                    setTiku={setTiku}
                    setCommon={setCommon}
                    onTestLlm={handleTestLlm}
                    testingLlm={testingLlm}
                  />
                </div>
              )}

              {tab === 'common' && config && (
                <div className="panel-fade">
                  <CommonView config={config} setCommon={setCommon} />
                </div>
              )}

              {tab === 'notify' && config && (
                <div className="panel-fade">
                  <NotifyView
                    config={config}
                    setNotify={setNotify}
                    onTestNotify={handleTestNotify}
                    testing={testingNotify}
                  />
                </div>
              )}
            </div>
          </div>
        </Tabs.Root>
      </div>

      <Toaster
        theme={theme}
        position="bottom-right"
        offset={20}
        richColors={false}
        closeButton={false}
        icons={{
          success: <CircleCheck size={16} strokeWidth={2} />,
          error: <CircleX size={16} strokeWidth={2} />,
          info: <Info size={16} strokeWidth={2} />,
          warning: <TriangleAlert size={16} strokeWidth={2} />,
        }}
        toastOptions={{
          duration: 3200,
          classNames: {
            actionButton: 'sonner-action-btn',
            toast: 'sonner-toast-custom',
          },
        }}
      />
    </Tooltip.Provider>
  );
}

function prevMapSize(m) {
  return Object.keys(m).length;
}
