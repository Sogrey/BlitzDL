# BlitzDL 开发状态交接（DEV-STATUS）

> 最后更新：2026-12-13 · 当前版本 **v0.3.12**（latest）· 本期规划任务全部完成并发版，main 与远端同步
> 用途：新对话 / 新协作者快速接入。**改完重要节点请更新本文件**（顶部日期 + 版本 + 状态表）。

## 一分钟速览

| 项 | 值 |
| --- | --- |
| 项目 | BlitzDL：免费开源多线程下载器（对标 IDM/迅雷极简版），MIT |
| 技术栈 | Rust（core/CLI）+ Tauri 2 + Vue3/TS/Vite + MV3 浏览器扩展 |
| 仓库 | `F:\github\sogrey\blitzdl`，远端 `git@github.com:Sogrey/BlitzDL.git`（SSH 推送，gh CLI 不可用，CI 用 REST API 轮询） |
| 当前版本 | **v0.3.12**（tag 已推，Release 16 资产，latest.json 三平台签名，CI run 49010063849 success） |
| 测试水位 | **Rust 61 例 + 前端 83 例全绿**；CI 4 个 job（Test×3 平台 + Frontend） |
| 已装体验证 | 本机 `F:\AI\BlitzDL` 已 OTA 升至 0.3.12（约 86s）；语言切换中英往返 + 重启记忆均真机验证通过 |
| 本期进度 | **i18n 完成并已发版**（vue-i18n zh-CN/en-US + 顶栏一键切换 + localStorage 持久化，前端测试 61→83）；路线图下期任务全部清零 |
| 中期待办 | Edge 商店上架、Windows Authenticode 证书（均为用户决策项） |

## 仓库地图

```
crates/blitzdl-core      下载引擎/manager/校验/HLS/yt-dlp（37+9+9 测试）
crates/blitzdl-cli       CLI（clap + indicatif）
apps/desktop             Vue 前端（src）+ Tauri 壳（src-tauri）
  src/App.vue            主界面（更新提示条、扩展面板、恢复任务、语言切换）
  src/components/        AddTaskPanel / TaskCard（各有 *.test.ts）
  src/i18n/              zh-CN / en-US 文案 + 检测/持久化 + testing 工具（key 集合一致有测试保证）
  src/composables/       useTasks（IPC 事件 store）/ useUpdater（更新状态机，文案由注入的 t 生成）
  src/lib/format.ts      fmtBytes/fmtEta/percent/statusKey（+ 测试）
  src/types.ts           与 Rust TaskInfo 镜像的类型与判定函数（+ 测试）
  src-tauri/src/lib.rs   全部 command + 事件循环 + 插件装配（~900 行，核心文件）
  src-tauri/src/store.rs 任务快照（tasks.json 原子写/节流/200 条上限）
  src-tauri/src/dailylog.rs 按日日志文件（fern DateBased 自定义 target）
  src-tauri/nsis/        installer.nsi（passive 更新防文件占用已加固）
apps/extension           MV3 扩展（manifest.json 的 key 锁定扩展 ID）
.github/workflows/       ci.yml（Rust×3 + Frontend）、release.yml（tag 触发）
```

## 发版 SOP（用户已授权的固定流程，照做即可）

版本号必须同步 **4 处**：`Cargo.toml`(workspace.package) / `apps/desktop/package.json` /
`apps/desktop/src-tauri/tauri.conf.json` / `apps/extension/manifest.json`，然后 `cargo check` 刷新 `Cargo.lock`。

```powershell
# 0) 提交功能改动后升版
git commit -m "chore(release): 版本升级至 X.Y.Z"
# 1) 重打 CRX3（输出 apps/desktop/src-tauri/crx/，已 gitignore）
$env:BLITZDL_CRX_KEY_PATH="C:\Users\Administrator\.blitzdl\blitzdl-extension-private.pem"
node apps\desktop\scripts\pack-crx.mjs
node .temp\verify-crx.mjs   # 可选：校验扩展 ID 一致
# 2) 同步 gh-pages（扩展在线更新源：crx + update.xml version）
#    git clone -b gh-pages（SSH）到 .temp\gh-pages → 替换 extension\blitzdl-extension.crx
#    → update.xml 改 version="X.Y.Z" → commit+push → 删临时目录
# 3) 打 tag 推送（触发 Release workflow）
git tag vX.Y.Z; git push origin main vX.Y.Z
# 4) 轮询 CI（约 9~16 分钟）：
#    Invoke-RestMethod "https://api.github.com/repos/Sogrey/BlitzDL/actions/workflows/release.yml/runs?per_page=1"
# 5) 验证：Release 资产 = 16 个；latest.json version 正确（走 ghfast.top 镜像可取）
# 6) 真机 OTA：启动 F:\AI\BlitzDL\blitzdl-desktop.exe → 点版本号 →（更新条）下载并安装
#    → 应用自动退出 → NSIS 静默安装 → 自动拉起。UIA 可自动点击：
#    AutomationElement.FromHandle(MainWindowHandle) → Name="vX.Y.Z" / "下载并安装" → Invoke()
```

**前置条件（已就绪，勿重复创建）**：GitHub Secrets `TAURI_SIGNING_PRIVATE_KEY`、
`TAURI_SIGNING_PRIVATE_KEY_PASSWORD`、`BLITZDL_CRX_KEY` 已由用户配置。

## 凭据与本机环境（只记路径，勿把私钥内容写进任何文件/日志）

| 名称 | 位置 |
| --- | --- |
| 扩展签名私钥 | `C:\Users\Administrator\.blitzdl\blitzdl-extension-private.pem`（旧泄漏版 `…LEAKED.pem` 仅留证，勿用） |
| 扩展 ID | `dpmihmfoalenmdodnpkapinocedodcpl`（manifest `key` 锁定，换钥即换 ID） |
| 更新签名私钥/公钥 | `C:\Users\Administrator\.tauri\blitzdl-updater.key` / `.key.pub`（公钥已在 tauri.conf.json updater.pubkey） |
| 更新私钥密码 | `C:\Users\Administrator\.blitzdl\blitzdl-updater-password.txt` |
| 安装目录 | `F:\AI\BlitzDL`（含随包 crx 与解压扩展目录） |
| 任务快照 | `%APPDATA%\top.sogrey.blitzdl\tasks.json` |
| 日志 | `%LOCALAPPDATA%\top.sogrey.blitzdl\logs\blitzdl-YYYY-MM-DD.log`（保留 14 天） |
| Rust 环境 | CARGO_HOME=`D:\Programs\rust\cargo`，CARGO_TARGET_DIR=`D:\Programs\rust\target`，走 rsproxy 镜像 |
| ffmpeg | `D:\Programs\ffmpeg\bin`（HLS 合并用） |
| .temp/ | 一次性脚本与截图（已 gitignore，可随时清理） |

## 常用验证命令

```powershell
cargo check --workspace                      # Rust 编译
cargo test --workspace                       # Rust 61 例
cd apps\desktop
pnpm exec vue-tsc --noEmit                   # 前端类型
pnpm test                                    # 前端 83 例（Vitest）
pnpm build                                   # 构建（含类型检查）
pnpm tauri dev                               # 本地起桌面端（单实例：先关已装版本）
pnpm tauri build --bundles nsis              # 本地产安装包（需签名 env，见发版 SOP）
```

## 协作与提交规则（用户既定偏好，新会话请遵守）

**提交规则——语义分组提交（Conventional Commits）：**

- 格式：`<type>(<scope>): <中文描述>`，scope 取仓库模块（`core` / `cli` / `desktop` /
  `extension` / `docs` / `release` 等），描述写中文。
- **一次提交只做一件事**：功能代码、配套测试、文档更新分开提交；不要把不相关改动混进同一笔。
  参考近期提交历史：
  - `feat(desktop): 界面 i18n：vue-i18n 中英双语 + 顶栏一键切换与持久化`（功能+测试，同属一个 feature）
  - `docs: 路线图勾选界面 i18n 完成，同步 DEV-STATUS 状态与后续计划`
  - `chore(release): 版本升级至 0.3.12`（版本号 4 处 + Cargo.lock 专笔提交）
- 动手前先问用户要方案确认（方案先行，确认后再写代码）；提交信息按上述规范写，不写 wip/杂项。

**推送与敏感操作：**

- 推送远端（push）前需经用户确认，推完口头汇报提交区间。
- **对外发布（打 tag / gh-pages 更新）必须按发版 SOP 走，且需用户明确确认。**
- 删除文件/目录、改写 git 历史、轮换密钥等敏感操作必须逐次确认，不得自作主张。
- 敏感权限弹窗/UAC 类自动化过程中出现异常，停下报告而不是重试硬闯。

**发版节奏：**

- 纯文档改动不发版，攒到下个功能版一起走；用户可见的功能变化才升版。
- 版本号多处同步清单见发版 SOP，勿遗漏。发版后必做真机 OTA 闭环验证。

**日常开发约定：**

- **分支策略：只维护 `main` 一条长期分支。** 旧 `dev` 分支已于 2026-12-13 删除（本地 + 远端，
  tip `b711b46` 本就是 `main` 的祖先提交，无代码丢失）；如需功能分支，短期存在、合并后即删。
- **`.temp/` 是用户私有临时目录**（已在 `.gitignore`），可长期保留，不要清理、不要提交。
- 完成/修改任何重要节点后，**同步更新本文件**（顶部日期 + 版本 + 速览表）；
  已踩的新坑记入「踩坑清单」（按序号追加）。
- 新增界面文案必须同时维护 `src/i18n/zh-CN.ts` 与 `en-US.ts`（有测试保证两份 key 集合一致、
  插值符对齐，缺一份会挂 CI）；key 按模块分组（`app.*` / `status.*` / `addTask.*` / `task.*`）。
- 交互式操作（确认/取消）用 y/n 提示，回车默认确认；UI 偏好图标按钮、紧凑布局、深色主题。

## 版本历史简表（近几版）

| 版本 | 日期 | 要点 |
| --- | --- | --- |
| v0.3.12 | 2026-12-13 | 界面 i18n（zh-CN/en-US + 顶栏切换 + 持久化），前端测试 61→83 |
| v0.3.11 | 2026-12-12 | 按日日志（tauri-plugin-log + 自定义 Dispatch），时区修复 |
| v0.3.10 | 2026-12-12 | 日志接入、时区踩坑修复 |
| v0.3.9 | 更早 | 「打开日志目录」入口、滚动日志 |
| …… | | 详见 `git log --oneline` 与 README 更新日志章节 |

## 已实现功能（一句话版，细节见 README 中英双份）

多线程分块下载 / 断点续传（If-Range）/ 段进度条（BitComet 风格）/ 限速（任务+全局）/
MD5·SHA1·SHA256 校验 / 代理 / 批量 / HLS→mp4（AES-128、fMP4）/ 视频页解析（内置 yt-dlp）/
深链 `blitzdl://add?url=` / Chrome·Edge 扩展接管下载 / 扩展双安装路径（管理员策略 + 引导式）/
应用内自动更新（minisign，无证书可更）/ 启动静默自检 + 5s 倒计时关闭提示条 / 任务列表跨重启持久化 /
按日日志 + 状态栏打开日志目录 / 前端单测 + CI。

## 设计决策要点（避免新对话走回头路）

- **扩展分发**：Chrome 走 HKLM 策略强制安装（管理员一键）；Edge 非域机器官方**只允许商店**，
  所以 Edge 用「引导式安装（加载解压扩展）」；Edge 上架商店列为待办（需开发者账号，用户已定"后续再说"）。
- **自动更新签名用 minisign 密钥**（tauri-plugin-updater），与 Windows Authenticode 无关；
  Authenticode 只影响**首次安装**的 SmartScreen 提示，待办。
- **passive NSIS 更新**必须：前端安装前 `exit(0)`（不是 relaunch）+ 安装器等待/强杀旧进程再写 exe；
  更新完成后由安装器 `/R` 拉起。已全链路验证。
- **任务持久化语义**：重启后未完成任务一律归一化为「已暂停」，用户手动继续；最多保留 200 条。
- **日志**：release=Info 级、dev=Debug；只记关键事件（启动/退出/恢复/任务终态/深链），进度不记；
  URL 记录前剥掉查询串（防签名 token 泄漏）；按日分文件（fern `date-based` feature + `TargetKind::Dispatch`）。
- **macOS 桌面端仅 Apple Silicon**（GitHub 无 Intel runner），README 已注明；CLI 双架构都有。

## 踩坑清单（高频复发，务必先看）

1. `invoke_handler!` 里的 Windows 专属命令**必须**分 `#[cfg(windows)] / #[cfg(not(windows))]` 两个分支注册，
   否则 Linux/macOS 编译失败（宏展开是直接符号引用）。
2. `release.yml` 的 Flatten assets 白名单**必须含 `*.sig`**，否则 latest.json 与签名不发布；
   不要给这一步加 `continue-on-error`（会掩盖失败）。
3. 版本号 4 处 + `Cargo.lock` 一起提交；`tauri.conf.json` 的 version 与 Cargo workspace version 是两个地方。
4. tauri-plugin-log 的 `LogDir` 是**单文件**大小滚动；按日分文件要自定义 `TargetKind::Dispatch`。
   `timezone_strategy(UseLocal)` 忘了就会行内时间戳回 UTC（0.3.10 的教训，0.3.11 已修）。
5. `edge://extensions` **拒绝**程序化交互（UIA Invoke 与 SendKeys 无效），必须人工点；
   解压加载的扩展记录在 **Secure Preferences**（不是 Preferences），查装没装上要看前者。
6. WebView2 输入框无法用 UIA SetValue/SendKeys 灌值；但按钮 **InvokePattern 可用**（本应用实测有效）。
7. 推 GitHub 偶尔 HTTPS 挂，**优先 SSH**；`gh` CLI 本机不可用，CI 状态用 `Invoke-RestMethod api.github.com`。
8. `pnpm tauri dev` 与已装应用共单实例标识 `top.sogrey.blitzdl`：起 dev 前先关已装版本。
9. Release CI 约 9~16 分钟，轮询间隔 60s 即可，勿频繁重试。
10. 前端新增测试文件后要确保 `vue-tsc --noEmit` 通过（测试 helper 参数记得给默认值）。
11. **OTA 后本地验证若出现“语言偏好丢失/界面回退”类怪象，先查孤儿 WebView 进程**：OTA 强杀旧进程后
    `msedgewebview2.exe` 可能残留并占用 `EBWebView` 数据目录，新实例会挂到陈旧浏览器进程上读到旧
    localStorage。排查：`Get-CimInstance Win32_Process -Filter "Name='msedgewebview2.exe'"` 找
    `--user-data-dir` 含 `top.sogrey.blitzdl` 的残留并结束，再做干净复验（0.3.12 发版当晚实际遇到，
    清理后语言切换/重启记忆全部正常，非产品缺陷）。
12. PowerShell UIA 自动化：命令行里直接写中文字符串匹配 `Name` 属性可能因编码不匹配而找不到，
    改用 `[char]0x4E2D` 这类码位构造或按名称长度筛按钮；WebView2 按钮的 `InvokePattern` 可用。

## 后续计划（按优先级）

| 优先级 | 项 | 说明 |
| --- | --- | --- |
| 中 | 下载引擎稳定性 / 慢段救援调优 | 用户已定"按需推进"。慢段救援（slow-segment rescue）只在单连接被 CDN 限速时生效，可继续优化判据（阈值、救援次数、多段并发）与失败重试路径；目标是提升大文件一次成功率、压缩长尾耗时。 |
| 中 | 直播流录制（无 ENDLIST 的 HLS） | 用户已定"按需推进"。当前 live playlist 直接拒绝；需轮询刷新 playlist、增量落盘、停止条件与 ffmpeg 合并策略。 |
| 中 | Edge 加载项商店上架 | 需开发者账号 + 描述/权限说明/隐私声明，审核 1~7 天；上架后 Edge 一键安装完整可用。用户已定"后续再说"。 |
| 中 | Windows Authenticode 证书 | OV 约 1000~2000 元/年 + 身份审核；解决首次安装 SmartScreen，不影响更新。用户决策项。 |
| 低 | Torrent / Metalink | 借助外部工具，路线图遗留。 |
| 忽略 | GitHub Pages 部署空转 | gh-pages 只当扩展文件 CDN 用；Pages 构建每 push 跑一次但无害。 |

> 已完成（2026-12-13）：**v0.3.12 发版**（i18n + 前端 83 例测试 + CI）。发版后 gh-pages 已同步
> crx 与 update.xml（d0c6fb0）；真机 0.3.11→0.3.12 OTA 约 86s 完成；语言切换（中↔英）与
> 重启记忆均真机验证通过。**本期全部规划任务收尾。**

> 已完成（2026-12-13）：**界面 i18n**。vue-i18n 11 + Composition API；`src/i18n/` 双语目录；
> 顶栏地球按钮一键切换（`otherLocale`），选择写入 `localStorage["blitzdl.locale"]`，
> 首启无记录时跟随系统语言，`<html lang>` 同步；useUpdater 文案改为注入 `t` 函数生成；
> `format.statusText` → `statusKey`（返回 key，未知状态回退原值）；TaskCard 分段状态改为
> 语义枚举 + i18n key；Rust 侧日志/错误文案保持中文不本地化。测试新增 22 例（key 集合一致、
> 空串、插值符对齐、语言检测/持久化、组件双语渲染、App 级切换），前端 61 → 83 例。

## 新对话开场建议

1. 先读本文件 + `README.zh-CN.md`（功能/发版章节）；
2. `git log --oneline -10` 与 `git status` 确认有没有未提交的半成品；
3. 动手前跑一遍 `cargo test --workspace` 与 `pnpm test` 确认基线全绿；
4. 遵守「协作与提交规则」一节（方案先行 / 语义分组提交 / 推送与发版先确认）；
   界面偏好图标按钮/紧凑布局/深色主题，文档用中文；
5. 涉及删除、改写历史、轮换密钥、对外发布等敏感操作仍需用户明确确认。

> AI生成
