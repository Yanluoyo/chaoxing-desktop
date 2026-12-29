# chaoxing-desktop

基于 Rust + Tauri 2 的超星学习通自动任务桌面助手。单文件免安装，支持视频、阅读等任务点自动刷课和 AI 章节测验。

![界面预览](docs/screenshots/courses-light.png)

## 下载

前往 [Releases](https://github.com/Yanluoyo/chaoxing-desktop/releases) 下载最新的 `chaoxing-desktop.exe`，双击即可运行（需要 Windows 10/11 自带的 WebView2）。

## 使用

1. **填账号**：打开左侧「通用设置」，填写超星手机号和密码（或开启 Cookie 登录并粘贴 Cookie）。
2. **填 AI 接口**：打开左侧「自动答题」，填写 OpenAI 兼容接口的 **Endpoint**、**API Key** 和**模型名称**（例如 DeepSeek、通义千问等均可），可先点「测试连接」确认可用。
3. **保存配置**：点击右上角「保存配置」。
4. **开始学习**：回到「课程任务」，点击「登录并拉取课程」，勾选课程后点「开始学习」。

几点说明：

- **只刷部分章节**：未填写完整的 AI 接口信息会自动跳过章节测验，不影响视频、阅读等其它任务。
- **提交保护**：默认只保存答案草稿而不正式提交试卷，可在超星网页端核对后再提交；如需自动提交，在「自动答题」页打开对应开关。
- **倍速**：视频倍速支持 `1×`、`1.25×`、`1.5×`、`2×` 四档，建议直接选最高。

## 配置文件

程序默认在**运行目录**下读写 `config.ini`，内容包括账号密码、登录 Cookie（自动写入）、AI Key 等敏感信息。**请勿将 `config.ini` 上传到公开仓库或发给他人。**

## 自行编译

需要 Rust（MSVC 工具链）和 Node.js：

```bash
cargo build --release --manifest-path src-tauri/Cargo.toml
```

产物位于 `target/release/chaoxing-desktop.exe`。如果修改了 `ui-src/` 下的前端代码，先执行 `node ui-src/build.mjs` 再运行上面的编译命令。

## 免责声明

本项目仅供学习交流使用，与超星公司无关。使用自动化工具可能违反学校教学规定或平台规则，由此产生的账号或成绩后果由使用者自行承担。

## 开源协议与致谢

本项目基于 [GPL-3.0](LICENSE) 协议开源。

- 业务逻辑与协议实现参考自开源项目 [Samueli924/chaoxing](https://github.com/Samueli924/chaoxing)，在此感谢原作者及贡献者。
