# chaoxing-desktop

**超星学习通自动任务助手 · Rust + Tauri 2 原生桌面客户端**

<p align="left">
  <img src="https://img.shields.io/badge/License-GPL--3.0-blue.svg" alt="License: GPL-3.0" />
  <img src="https://img.shields.io/badge/Rust-stable-orange.svg" alt="Rust" />
  <img src="https://img.shields.io/badge/Tauri-2.0-24C8D9.svg" alt="Tauri 2" />
  <img src="https://img.shields.io/badge/React-19-149ECA.svg" alt="React 19" />
  <img src="https://img.shields.io/badge/Platform-Windows%2010%20%7C%2011-blue.svg" alt="Platform" />
</p>

将超星课程任务点自动化搬进一个轻量、免安装的单文件桌面程序：勾选课程、后台并发刷课、纯 AI 接口（OpenAI 兼容协议）答题、实时进度与彩色分级日志、浅深色主题切换，以及任务完成后的外部消息推送。

## 与原项目的关系（致谢与出处）

本项目衍生自开源项目 **`chaoxing`**（超星学习通自动化完成任务点 Python 命令行版）：

- **原项目名称**：`chaoxing`
- **原项目地址**：<https://github.com/Samueli924/chaoxing>
- **原作者与贡献者**：[`Samueli924`](https://github.com/Samueli924) 以及 `chaoxing` 仓库的所有贡献者

`chaoxing-desktop` 使用 **Rust** 重写了后端网络协议、加密登录、任务点处理、题库调度与 TTF 字体解密逻辑，并采用 **Tauri 2 + React 19** 构建了独立的图形桌面界面。原 Python 项目的业务规则与接口流程是本实现的核心参考依据。本项目**非超星学习通官方客户端**，与超星公司无任何隶属关系。

## 界面预览

| 浅色模式 · 课程任务 | 深色模式 · 题库与答题 |
| :---: | :---: |
| ![浅色模式课程任务界面](docs/screenshots/courses-light.png) | ![深色模式题库与答题界面](docs/screenshots/tiku-dark.png) |

| 深色模式 · 课程任务 | 浅色模式 · 通用设置 |
| :---: | :---: |
| ![深色模式课程任务界面](docs/screenshots/courses-dark.png) | ![浅色模式通用设置界面](docs/screenshots/common-light.png) |

## 功能特性

### 核心自动化
- **多种登录方式**：手机号 + 密码登录（AES-CBC 密码加密，与原接口一致）、Cookie 登录；登录态 Cookie 本地持久化（`cookies.txt`），下次启动自动尝试复用。
- **课程管理**：一键拉取全部课程（含班级任务、课程 ID、教师与 `cpi` 信息），支持关键词搜索、全部/已选筛选、全选与清空勾选。
- **任务点类型**：支持视频/音频、章节测验（自动查题作答）、阅读、文档、直播等任务点的协议处理，并自动完成进行中的**普通签到**活动、累加章节学习次数。
- **并发与重试控制**：章节级并发执行（可调并发上限与操作间隔/速度），支持随时点击「停止」中断后续调度；任务失败支持重试（默认最多 5 次）或跳过（`continue`）。
- **任务点状态感知**：自动识别已完成、未解锁/锁定、已关闭的任务点并按策略跳过或提示。

### AI 答题与防错机制
- **纯 AI 接口答题**：仅使用 **OpenAI 兼容协议** 的大模型接口（如 DeepSeek、通义千问、OpenAI、Kimi、智谱 GLM 等），界面内置常用服务商快捷填充，也可自定义任意兼容接口地址。
- **错题反馈自动重做**：开启「答错自动重做」后，若成绩检查存在错题，会把错题反馈一并交给 AI 重新推理作答。
- **答案覆盖率保护**：可配置最低可提交覆盖率（`cover_rate`）。未达覆盖率时默认只保存答案草稿而不正式提交，可在网页端人工核对后再提交；支持开启「达到覆盖率后正式提交答案」。
- **答案一致性校验**：对 AI 返回文本做相似度比对与格式归一，降低选错项、多空乱序的风险。
- **本地答案缓存**：AI 生成的答案写入运行目录下的 `cache.json`，相同题目优先命中缓存，减少 Token 消耗与接口限流。

### 纯 Rust 字体反混淆
- 内置纯 Rust TTF 解析器（`glyf` / `loca` / `post` / `cmap`，支持复合字形递归展开与 `post` 3.0 下的 Adobe Glyph List 名称映射），直接计算字形轮廓 MD5 并匹配内置字体哈希映射表，再经康熙部首归一化还原中文。
- **不依赖 Python、`fontTools` 或任何外部脚本**，字体对照数据已内嵌进可执行文件。

### 桌面体验与通知
- **现代化扁平 UI**：基于 Base UI 无样式可访问性原语 + Sonner 通知 + NumberFlow 数字动画构建，遵循统一设计令牌（详见 [`DESIGN.md`](DESIGN.md)）。
- **深浅色主题**：一键切换浅色/深色，带从点击位置扩散的圆形 View Transition 过渡动画（自动适配系统减少动态效果设置），主题选择持久化记忆。
- **实时控制台**：Rust 后端日志实时推送到前端，支持按「全部 / 警告与错误」筛选、自动滚动开关与一键导出日志文件。
- **外部消息推送**：支持 **Server酱（ServerChan）**、**Qmsg 酱**、**Bark（iOS）**、**Telegram Bot** 四种通知渠道。
- **配置文件互通**：默认读写程序运行目录下的 `config.ini`，格式与原 Python 版 INI 配置兼容，支持界面内导入其他配置文件、导出/另存为到任意位置。

## 运行环境要求

### 直接使用（推荐）
- **操作系统**：Windows 10 / 11（64 位，x86_64）。
- **WebView2 Runtime**：界面渲染依赖微软 WebView2 运行时。Windows 11 与绝大多数 Windows 10 均已预装；若启动提示缺少 WebView2，可从微软官网下载 Evergreen Bootstrapper 安装。
- 无需安装 Python、Node.js 或 Rust 工具链。

## 快速上手

1. **获取程序**：从本仓库 [Releases](https://github.com/Yanluoyo/chaoxing-desktop/releases) 页面下载编译好的 `chaoxing-desktop.exe`（或按下文自行编译），放入任意文件夹后双击运行。
2. **填写账号**：进入左侧「**通用设置**」，填写超星手机号与密码（或开启 Cookie 登录），点击右上角「**保存配置**」。默认保存路径为程序运行目录下的 `config.ini`。
3. **配置 AI 接口**：进入「**题库与答题**」，在「快速选择服务商」中选择 DeepSeek、通义千问等预置项（或手动填写自定义 OpenAI 兼容接口地址），填入 **API Key** 和 **模型名称**，可先点「测试连接」验证可用性。修改后记得点击「保存配置」。
4. **拉取并勾选课程**：回到「**课程任务**」，点击「**登录并拉取课程**」。登录成功后左侧会列出全部课程，勾选需要学习的课程（可用搜索框快速过滤）。
5. **开始学习**：点击右上角蓝色「**开始学习**」按钮，中间区域实时刷新章节进度，下方控制台滚动输出详细日志。运行中可随时点击「停止任务」中断。

> **关于章节测验**：本版本仅支持 OpenAI 兼容 AI 接口答题，未填写完整的 Endpoint、API Key 和模型名称时会跳过章节测验（不影响视频、阅读等其它任务点）。接口调用会产生对应服务商的 Token 费用，请注意开启限额与告警。

## 文件保存在哪里

默认情况下，程序直接在当前运行目录（双击 exe 时即 exe 所在目录）读写以下文件：

| 文件 | 说明 | 是否应提交到 Git |
| --- | --- | --- |
| `config.ini` | 账号、AI 接口 Key 与模型、并发参数、通知配置等全部设置 | **否**（含敏感信息，已加入 `.gitignore`） |
| `cookies.txt` | 登录成功后持久化的超星会话 Cookie | **否** |
| `cache.json` | 题库查询结果本地缓存 | **否**（可选提交，但通常无需提交） |

界面上「保存配置」按钮左侧会显示当前加载的配置文件路径；「导入」可加载任意路径的 INI 文件，「另存为」可将当前配置导出到你指定的位置。

## 从源码构建

### 环境准备
1. **Rust（stable，MSVC 工具链）**：通过 [rustup.rs](https://rustup.rs/) 安装 `stable-x86_64-pc-windows-msvc`。
2. **Visual Studio 2022 Build Tools**：安装时勾选「**使用 C++ 的桌面开发**」（需要 MSVC 编译器与 Windows SDK）。
3. **WebView2 Runtime**（开发调试窗口运行时需要，一般系统已自带）。
4. **Git**。
5. （可选）**Node.js 20+**：仅在需要修改 `ui-src/` 下的前端源码时才需要安装，用于运行 esbuild。

### 编译与测试

本仓库已提交打包好的前端静态资源（`ui/app.js`、`ui/index.html`、`ui/styles.css`），因此**纯 Rust 编译无需安装 Node 依赖**：

```bash
# 克隆仓库
git clone https://github.com/Yanluoyo/chaoxing-desktop.git
cd chaoxing-desktop

# 运行后端单元测试（含字体黄金向量、AES 加解密、答案比对、登录加密等测试）
cargo test

# 编译优化后的单文件可执行程序
cargo build --release
```

编译产物位于：

```text
target/release/chaoxing-desktop.exe
```

直接双击即可运行（配置默认保存在该 exe 同级目录）。

> **国内 crates 镜像**：仓库的 `.cargo/config.toml` 默认配置了 `rsproxy.cn` 稀疏镜像以加速国内拉取依赖。如果你在海外网络环境下构建且速度不理想，可删除或修改 `.cargo/config.toml`。

### 修改前端界面（可选）

前端 React 源码位于 `ui-src/src/`，设计规范见 [`DESIGN.md`](DESIGN.md)。修改源码后需重新生成静态 bundle：

```bash
cd ui-src
npm ci
npm run build
cd ..

# 重新编译 Rust，将最新 ui/app.js 内嵌进 exe
cargo build --release
```

`npm run build` 只负责生成 `ui/app.js`；`ui/index.html` 与 `ui/styles.css` 是直接维护的静态文件。

## 目录结构

```text
chaoxing-desktop/
├── Cargo.toml                  # Cargo workspace 与 release 优化配置
├── Cargo.lock
├── LICENSE                     # GNU GPL-3.0 许可证全文
├── README.md                   # 项目说明（本文件）
├── DESIGN.md                   # 桌面 UI 设计令牌与组件规范
├── .cargo/config.toml          # crates 镜像配置（默认 rsproxy 国内镜像）
├── .github/workflows/          # GitHub Actions 自动编译与 Release 发布工作流
├── docs/screenshots/           # README 界面预览截图
├── src-tauri/                  # Rust 核心与 Tauri 命令桥接
│   ├── Cargo.toml
│   ├── tauri.conf.json         # Tauri 窗口、bundle 与构建配置
│   ├── icons/                  # 应用图标
│   ├── resources/              # 内嵌字体字形 MD5 映射表
│   ├── tests/fixtures/         # 单元测试黄金向量数据
│   └── src/
│       ├── main.rs             # 桌面程序入口
│       ├── lib.rs              # Tauri 命令（登录、课程、启停任务、配置读写）
│       ├── auth.rs             # 登录、Cookie 持久化与登录态检查
│       ├── client.rs           # HTTP 会话、请求封装与验证码/加密支持
│       ├── cipher.rs           # AES 加解密工具
│       ├── config.rs           # INI 配置解析、保存与字段映射
│       ├── models.rs           # 课程、章节、任务点数据结构
│       ├── course.rs           # 课程列表、章节卡片与附件解析
│       ├── process.rs          # 课程普通签到与学习次数任务
│       ├── runner.rs           # 任务总调度（并发队列、停止信号、进度推送）
│       ├── font.rs / agl_table.rs # 纯 Rust TTF 字形解析与字体解密
│       ├── answer_check.rs     # 答案格式归一与相似度校验
│       ├── standard_names.rs   # 题型标准名称映射
│       ├── notify.rs           # Server酱 / Qmsg / Bark / Telegram 推送
│       ├── jobs/               # 视频/音频、章节测验、阅读/文档、直播任务实现
│       └── tiku/               # AI 答题调度、缓存与 OpenAI 兼容接口实现
├── ui/                         # 编译期直接内嵌的静态前端产物
│   ├── index.html
│   ├── styles.css
│   └── app.js                  # 由 ui-src 打包生成（已提交仓库，开箱即编）
└── ui-src/                     # 前端源码（React 19 + Base UI + Sonner）
    ├── build.mjs               # esbuild 打包脚本
    ├── package.json
    └── src/
        ├── main.jsx / App.jsx
        ├── components.jsx      # 统一封装的扁平开关、输入框、Tooltip 等组件
        └── views/              # 课程、题库、通用设置、外部通知四个视图
```

## 发布到 GitHub（维护者指南）

仓库已内置 `.github/workflows/release.yml`，支持在推送 `v*` 标签时自动在 Windows 环境下编译并上传单文件 exe 到 GitHub Release：

```bash
# 在 GitHub 网页新建一个空仓库后（不要勾选自动初始化 README）
git remote add origin https://github.com/Yanluoyo/chaoxing-desktop.git
git push -u origin main

# 发布一个版本：打 tag 并推送，GitHub Actions 会自动构建并发布 Release
git tag v0.1.0
git push origin v0.1.0
```

## 测试说明

运行 `cargo test` 会执行全部后端单元测试，覆盖：
- 纯 Rust 字体解密与内嵌合成 TTF 黄金向量对拍（含复合/嵌套复合字形与 2.0/3.0 格式 `post` 表，不依赖宿主机字体文件）；
- 登录 AES 参数构造与密码加密；
- 题目类型名称映射、多空与判断题答案归一/相似度比较；
- AI 接口 JSON 提取、题型 Prompt 组装与错题反馈重做逻辑；
- 签到活动过滤与结果判定、章节任务卡片过滤（含 `mid: null` 边界行为）。

## 免责声明

1. 本项目仅供**学习交流与技术研究**使用，旨在探讨 Rust 网络编程、协议分析与桌面应用开发。
2. 使用本工具可能违反超星学习通平台或所在学校/机构的教学管理规定，亦可能触发平台风控（如异常登录限制、学习记录清零或账号封禁）。**请在充分知情的前提下自行决定是否使用，并自行承担由此产生的一切后果。**
3. 请尊重知识产权与教师劳动成果，合理使用自动化功能。严禁将本工具用于商业代刷、售卖课程代练服务或其他盈利性用途。
4. 因使用本软件造成的任何直接或间接损失（包括但不限于成绩异常、账号受限、API 额度消耗、个人信息泄露），作者与贡献者概不负责。请妥善保管自己的账号密码与 AI API Key。

## 许可证

本项目采用 **GNU General Public License v3.0（GPL-3.0-only）** 开源协议发布，许可证全文见 [`LICENSE`](LICENSE) 文件。

由于本项目衍生自同样采用 GPL-3.0 协议的原项目 [`Samueli924/chaoxing`](https://github.com/Samueli924/chaoxing)，根据 GPL 许可证的传染性条款，任何分发本项目的副本或修改版本时，均须保留原项目版权声明并继续以 GPL-3.0 协议开源。

## 致谢

- 原项目 [`Samueli924/chaoxing`](https://github.com/Samueli924/chaoxing)：业务逻辑、接口协议与题库机制的原始实现与灵感来源。
- [Tauri](https://tauri.app/)、[React](https://react.dev/)、[Base UI](https://base-ui.com/)、[Sonner](https://sonner.emilkowal.ski/)、[NumberFlow](https://number-flow.barvian.me/)：构成桌面端体验的框架与组件。
- [`emilkowalski/skills`](https://github.com/emilkowalski/skills)：UI 动效、组件交互与视觉细节设计规范的参考来源。
- [rsproxy.cn](https://rsproxy.cn/)：Rust crates 国内镜像服务。
