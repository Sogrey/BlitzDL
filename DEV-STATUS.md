# BlitzDL 开发状态交接（DEV-STATUS）

> 最后更新：2026-12-19 · 当前版本 **v0.3.19 已发布**（Release `#25`，12 资产——macOS 两 job 又遇偶发 cancelled，需网页 Re-run 补 dmg；扩展交接改本地回环 + Alt 旁路，真机验证握手通过）· v0.3.18 为更新链路去第三方镜像 + 下载失败可重试（踩坑 #22）· 使用文档已上线 [Wiki](https://github.com/Sogrey/BlitzDL/wiki)（9 页）· 二期已出开工方案（仅规划、未开工）
> 用途：新对话 / 新协作者快速接入。**改完重要节点请更新本文件**（顶部日期 + 版本 + 状态表）。

## 一分钟速览

| 项 | 值 |
| --- | --- |
| 项目 | BlitzDL：免费开源多线程下载器（对标 IDM/迅雷极简版），MIT |
| 技术栈 | Rust（core/CLI）+ Tauri 2 + Vue3/TS/Vite + MV3 浏览器扩展 |
| 仓库 | `F:\github\sogrey\blitzdl`，远端 `git@github.com:Sogrey/BlitzDL.git`（SSH 推送，gh CLI 不可用，CI 用 REST API 轮询） |
| 当前版本 | **v0.3.19**（已发版；本机 `F:\AI\BlitzDL` 已装并验证握手） |
| 发版记录 | 2026-12-14 v0.3.16；2026-12-16 v0.3.17（踩坑 #21）；2026-12-17 v0.3.18（踩坑 #22，`#24`，12 资产 macOS job cancelled）；2026-12-19 v0.3.19（踩坑 #23）：升版 `3e10a79` → CRX3 重打（ID 校验一致，34348B）→ gh-pages `1fd3cf3` → tag → Release `#25` Publish success；**12 资产，latest.json 0.3.19、windows/linux 带签名直链**（macOS 两 job 又遇 cancelled，同 `#24` 形态，待网页 Re-run） |
| 测试水位 | **Rust 93 例 + 前端 128 例全绿**（本地：桌面端 9→16，handoff 占 7）；CI 4 个 job（Test×3 平台 + Frontend） |
| CI 状态 | v0.3.19：main `CI #55` failure 仅 macOS job cancelled（win/ubuntu/frontend 全绿）；Release `#25` Publish success；latest.json 已核（version 0.3.19，两平台签名，无镜像域） |
| 已装体验证 | 本机 `F:\AI\BlitzDL` 已装 **0.3.19**（FileVersion 0.3.19，本地构建 SHA256 `be7463ff…`）；日志确认「扩展回环桥监听 127.0.0.1:39100」；**用户真机确认：扩展重新加载后点下载→应用弹预填面板，握手有效**（无协议窗、无丢下载） |
| 本期进度 | 一期全部完成并发布；v0.3.17/v0.3.18/v0.3.19（扩展回环交接 + Alt 旁路，踩坑 #23）均已发版；二期方案未开工 |
| 中期待办 | Edge 商店上架、Windows Authenticode 证书（均为用户决策项） |
| 文档入口 | 使用文档：<https://github.com/Sogrey/BlitzDL/wiki>（9 页 + 侧边栏）；**内容源目录 `.temp/wiki/`，Wiki 克隆 `.temp/wiki-repo/`**（均本地未入库，改完 `git push` 到 wiki 仓库即可）；开发者手册：仓库根 `DEV-STATUS.md` |

## v0.3.16 待发版内容（2026-12-14）

| 类型 | 提交 | 内容 |
| --- | --- | --- |
| fix | `8979e02` | **手动「新建下载」按钮无效**：`ea604a7`（v0.3.0）把面板渲染条件改为 `showAdd && addQueue.length`（深链队列），手动入口未入队 → 面板永不渲染；修复为手动打开压入空串哨兵（深链 URL 永不为空，两入口天然区分），深链与手动共存语义顺带修好；前端 120→122（2 例回归） |

> v0.3.16 流程（已执行到推送）：升版 e14c85e → CRX3 重打且扩展 ID 校验一致 → gh-pages 同步
> crx+update.xml（35bb65d，中途误改 XML 声明 version 已修复后强推）→ tag v0.3.16 推送
> （main 88eb0dd..e14c85e，4 笔）。**Release CI 与真机 OTA/按钮复验未做**（用户指示只推不轮询）：
> 下次对话第一步核对 Release run 与 16 资产，真机升级后手动点「新建下载」复验。

## v0.3.15 发版内容（2026-12-14，v0.3.14..030d355，17 笔）

| 类型 | 提交 | 内容 |
| --- | --- | --- |
| feat | `c3b246f` | 新建下载按 URL 精确匹配历史任务：重复提示 + 重新下载/继续/定位 + 文件存在性 |
| feat | `5907755` `ebaea92` | 引擎诊断统计随进度上报 + 任务卡诊断行 / 失败日志摘要（重试·救援命中·加速停发） |
| fix | `f571bec` | 救援连接计入活跃连接数（此前击杀开关从未触发） |
| fix | `3728785` | 救援发布闸门：验证结论落地前拒发新窗口（消除 5s/6s 竞态） |
| fix | `e524096` | 重新下载成功后重探文件存在性，恢复置灰的完成态按钮 |
| ci | `09ee536` | 测试失败自动注解用例名 + 上传日志产物 |
| feat | `ad15523` | **换源续传 relink**（probe_url/allow_validator_change/manager.relink_task/CLI --relink-url）+ **保留服务器 mtime**（三态/File::set_modified）+ **cf-mitigated 识别**（五处响应点/永久错误不烧重试）；附带修复硬失败后空闲 worker 等窗死锁 |
| feat | `38743eb` | 换源续传 UI（右键菜单+RelinkDialog 预检弹窗）、mtime 全局默认（settings.json）+ 新建面板三态 |
| docs | 6 笔 | DEV-STATUS 同步与踩坑 #14~#18 |
| chore | `030d355` | 版本 4 处升 0.3.15 + Cargo.lock |

> 发版记录（2026-12-14）：CRX3 重打（扩展 ID dpmihmfoalenmdodnpkapinocedodcpl 校验一致）→
> gh-pages 同步 crx+update.xml（f172a3b）→ tag v0.3.15 → Release CI 10/10（含 Browser extension、
> Desktop×3、CLI×5、Publish Release）→ 16 资产齐、latest.json version=0.3.15 三平台签名 →
> 真机 OTA 闭环（已装 exe FileVersion=0.3.15，UIA 树见「保留服务器时间」新控件）。

## 待决策与已知风险（接管先看）

- **下一版范围**：一期已清空。二期已有详细方案（「后续计划 → 二期开工方案」），**顺序与 4 项决策待用户确认**；建议 B1 实验 → 扩展桥 → 托管二进制抽层 → 直播录制 → 增量更新。
- **v0.3.16 发版验证：已结清（2026-12-15 核对）**。Release `run#22`（`e14c85e`）success；16 资产齐全（含
  `BlitzDL_0.3.16_x64-setup.exe` / `.dmg` / `.AppImage` / `.deb` / CLI 五包 / 扩展 zip / `latest.json` / `SHA256SUMS.txt`）；
  latest.json `version=0.3.16`、`pub_date=2026-12-14T15:12:32Z`，darwin-aarch64 / linux-x86_64 / windows-x86_64
  三平台均有签名（424/440/440 字符）；本机已运行 0.3.16，用户真机复验「新建下载」通过。
- **main CI 的 `5097257`（`run#47`）显示 failure，但实际是 macOS job `cancelled`**（windows/ubuntu/frontend 均 success，
  下一次 `5257fcf` 4/4 全绿）。ci.yml 无 concurrency 配置，属偶发取消；**以后看到 workflow failure 先查 job 结论**，
  `cancelled` 不等于测试挂。匿名 API 取不到 job 日志（踩坑 #17），只能靠 job 级结论判断。
- **macOS CI 历史失败**：v0.3.14 窗口期连续 3 次仅 macOS 挂，匿名拿不到 job 日志，无法指认具体用例；
  `f571bec` 修好计数缺陷后已连续绿（v0.3.15 全流程也未复现），倾向已解决（推断，非实证）。
  自 `09ee536` 起失败会自动注解用例名并上传日志，下次复发即可定位。
- **真机待观察**：跨盘另存为（copy+delete 降级）、换源续传/保留 mtime 的实际使用效果，
  待用户日常使用反馈（UI 已具备入口）。
- **换源续传语义边界**：假定新地址是同一文件的镜像（已下字节直接沿用）；无校验和时内容无法中途验证，
  UI 已提示建议填 checksum；`cf-mitigated` 只识别不绕过（合规底线，与 web_fetch 同一决策）。
- **`.temp` 竞品源码副本**：仅本机、未入 git；按借鉴规约只许提炼规格，勿提交、勿片段搬运。
- **用户决策项**：Edge 商店上架、Windows Authenticode 证书（均未排期）。
- **回环桥只做了“交 URL”这一层（0.3.19 待发）**：`handoff.rs` 现在是明文 loopback + Origin 白名单，
  没有配对令牌、不传 Cookie/请求头。二期方案里的“回环 WS + 配对令牌 + 头透传”仍未开工；真要传 Cookie
  必须先过安全评审（落盘/脱敏）并补隐私声明，别顺手接上。
- **0.3.19 的两处运营成本**：①扩展新增 `host_permissions: http://127.0.0.1/*`，自托管更新时浏览器会提示
  “扩展需要新权限”，用户点一次同意或重新加载解压缩扩展才生效；②Alt 旁路要用户主动授权“读取网页”，
  默认关闭——文档与 popup 都写明了原因（后台服务进程读不到键盘状态）。
- **待决策（同类口子的最后一处）**：应用接了交接、用户却关掉应用里的预填面板时，URL 仍会没落到任何地方
  （浏览器那边已按“已接受”取消）。两条候选：①面板关闭时把 URL 落成一条“已暂停”任务；②交接直接生成
  暂停任务、不弹面板。未定前不改，属已知残留风险。
- **v0.3.18 / v0.3.19 的 macOS 产物缺失（待重跑）**：Release `#24` 与 `#25` 里 `Desktop (macos-latest)` 与
  `CLI (macos-x86_64)` 两个 job 都在第 15 分钟被 `cancelled`（与 `run#47` 同一形态，**连续两版复现**，
  属 runner 侧问题；#25 里 `CLI (macos-aarch64)` 也被连坐取消，但 `blitzdl-v0.3.19-macos-x86_64.tar.gz`
  已在资产里）。因此 12 个资产、`latest.json` 只含 windows/linux，macOS 桌面用户这两版无法 OTA。
  修法：网页 Actions → Release `#25` → **Re-run failed jobs**（会连带重跑 Publish，追加 dmg 与
  latest.json 的 darwin 平台）。`gh` 未登录，API 重跑无凭据可用。若再复现，考虑给 macOS job 拆
  分阶段重试或 timeout 自适应，而非继续手点。
- **更新源的长期方案（待用户拍板，踩坑 #22 的后续）**：现为 GitHub 直链，本机实测约 13 KB/s 且会断流
  （2.94MB 安装包首次下载在 2.60MB 处 `ResponseEnded`，靠 Range 续传补齐）。候选：①自建源（`sogrey.top`
  或对象存储托管 `latest.json` + 安装包，需用户提供托管与上传方式）；②用 BlitzDL 自家多线程/续传引擎
  下载安装包（多前缀并行重试 + minisign 校验 + 交给 NSIS，约 1~2 天）。公共免费镜像当晚实测全挂，
  不可作为长期依赖。

## 仓库地图

```
crates/blitzdl-core      下载引擎/manager/校验/HLS/yt-dlp（Rust 全仓 86 例：单元 + 进程内 HTTP 集成）
crates/blitzdl-cli       CLI（clap + indicatif）
apps/desktop             Vue 前端（src）+ Tauri 壳（src-tauri）
  src/App.vue            主界面（更新提示条、扩展面板、恢复任务、语言切换）
  src/components/        AddTaskPanel / TaskCard（各有 *.test.ts）
  src/i18n/              zh-CN / en-US 文案 + 检测/持久化 + testing 工具（key 集合一致有测试保证）
  src/composables/       useTasks（IPC 事件 store）/ useUpdater（更新状态机，文案由注入的 t 生成）
  src/lib/format.ts      fmtBytes/fmtEta/percent/statusKey（+ 测试）
  src/types.ts           与 Rust TaskInfo 镜像的类型与判定函数（+ 测试）
  src-tauri/src/lib.rs   全部 command + 事件循环 + 插件装配（~1000 行，核心文件）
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
# 5) 验证：Release 资产 = 16 个；latest.json version 正确（取 Release 直链，manifest 里不应出现任何
#    第三方镜像域名——踩坑 #22）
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
| .temp/ | 一次性脚本与截图（已 gitignore，可随时清理）；含本地竞品源码参考副本，仅存于本机、未被 git 记录，勿提交、勿片段搬运 |

## 常用验证命令

```powershell
cargo check --workspace                      # Rust 编译
cargo test --workspace                       # Rust 86 例
cd apps\desktop
pnpm exec vue-tsc --noEmit                   # 前端类型
pnpm test                                    # 前端 120 例（Vitest）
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

**外部开源借鉴规约（用户 2026-12-13 定，长期有效）：**

> 原则：**借鉴思路与行为规格，不照抄代码**。可以参考、可以"变种重写"，但落地时必须是自己独立实现的版本。

- **GPL/AGPL 项目（本灾竞品即此类，GPL-3.0）：只取"行为规格"，不取代码。**
  - 可借鉴：算法判据与阈值、状态机、接口形态、参数组合、UI 交互顺序、错误分类；
  - 不可做：复制源码片段、逐行翻译式改写（Rust 重写 Python 仍可能构成衍生作品）、
    把其模块 vendored 进仓库、链接其代码；
  - 落地方式：先在提交/注释里写清"参考 <项目> <文件> 的行为：<一句话规格>"，再按本仓库架构独立实现。
- **MIT / Apache-2.0 / BSD / Unlicense 项目（如 N_m3u8DL-RE、hdiffpatch、yt-dlp）：可参考代码。**
  - 若复用片段或文件，必须保留原始版权与许可声明，并在 README/`NOTICE` 注明来源与版本；
  - 引为依赖（crate / 托管二进制）时同样在 README 与设置页写明许可；
  - 优先"调用"而非"拷贝"：能托管二进制或引依赖就不要把代码搬进来。
- **一律禁止**：整文件搬运、只改变量名/注释的"洗稿式"改写、截图式抄结构。
- **自查动作**：提交前对借鉴项做一次 diff 复读，若出现与上游同构的长段落（>20 行近似），
  推倒重写；不确定时先问用户，不自行判断"应该没问题"。
- 每次借鉴在提交信息里体现来源，例如
  `feat(core): 救援改为动态再切分（参考竞品的增益判定规格，独立实现）`。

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
| v0.3.19 | 2026-12-19 | 扩展交接改本地回环（先问再取消，应用缺席则浏览器照常下载）+ Alt 旁路真实现 + 移除协议弹窗；Rust 86→93（桌面端 9→16） |
| v0.3.18 | 2026-12-17 | 更新链路去第三方镜像（manifest 直链 + 端点精简 + 扩展 update.xml 直链）+ 下载失败可重试/手动下载；前端 123→128 |
| v0.3.17 | 2026-12-16 | 有任务仍显示「还没有下载任务」空状态修复（v-else 被 opError 提示条截胡，踩坑 #21） |
| v0.3.16 | 2026-12-14 | 手动「新建下载」按钮无效修复（v0.3.0 存量回归，踩坑 #20）；前端 120→122 |
| v0.3.15 | 2026-12-14 | 一期收口：失败可观测性 + 重复 URL 检测 + 救援发布闸门 + 换源续传 + 保留 mtime/cf-mitigated + 重新下载置灰修复 + CI 失败诊断；Rust 73→86，前端 102→120 |
| v0.3.14 | 2026-12-13 | 救援策略升级（多次再切分+增益验证+空片并吞，修复救援从未生效）+ 完成任务重新下载；Rust 测试 68→73 |
| v0.3.13 | 2026-12-13 | 下载完成操作：打开/所在文件夹/另存为-移动 + 状态化右键菜单 + 删除悬浮下拉 |
| v0.3.12 | 2026-12-13 | 界面 i18n（zh-CN/en-US + 顶栏切换 + 持久化），前端测试 61→83 |
| v0.3.11 | 2026-12-12 | 按日日志（tauri-plugin-log + 自定义 Dispatch），时区修复 |
| v0.3.10 | 2026-12-12 | 日志接入、时区踩坑修复 |
| v0.3.9 | 更早 | 「打开日志目录」入口、滚动日志 |
| …… | | 详见 `git log --oneline` 与 README 更新日志章节 |

## 已实现功能（一句话版，细节见 README 中英双份）

多线程分块下载 / 断点续传（If-Range）/ 段进度条（BitComet 风格）/ 限速（任务+全局）/
MD5·SHA1·SHA256 校验 / 代理 / 批量 / HLS→mp4（AES-128、fMP4）/ 视频页解析（内置 yt-dlp）/
深链 `blitzdl://add?url=` / 扩展经本地回环（127.0.0.1:39100+）交接下载（应用不在则浏览器照常下载）/
Chrome·Edge 扩展接管下载 / 扩展双安装路径（管理员策略 + 引导式）/
应用内自动更新（minisign，无证书可更）/ 启动静默自检 + 5s 倒计时关闭提示条 / 任务列表跨重启持久化 /
按日日志 + 状态栏打开日志目录 / 完成态文件操作（打开·所在文件夹·另存为）+ 重新下载 / 重复 URL 检测 /
换源续传（relink，CLI+GUI）/ 保留服务器修改时间（全局默认+每任务三态）/ cf-mitigated 人机验证识别 /
任务卡诊断统计行（重试·救援命中·加速停发）/ 前端单测 + CI（失败自动注解用例）。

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
13. **原慢段救援从未端到端生效**（v0.3.13 之前）：stale 判定丢弃 + 空闲 worker 提前退出 + 逐缓冲 EMA 被
    合包尖峰重置，三因叠加；且旧集成测试空转（probe 消耗节流名额）造成"救援已验证"的假象。教训：
    **"测试绿"≠"机制生效"**——慢路径覆盖型测试必须断言机制本身被触发（如窗口发布/认领次数、hits 计数），
    不能只断言总时长；测试服务器需避免把节流名额让给非受测连接。（6161b39 修复并补真实覆盖）
14. **Tauri 应用 UIA 自动化**：`Process.MainWindowHandle` 可能指向单实例辅助窗口（class
    `top.sogrey.blitzdl-sic`，UIA 树为空）；真窗口类名是 **Tauri Window**（标题「BlitzDL — 多线程下载器」），
    须 `EnumWindows` 按 PID+类名枚举获取；WebView2 的 UIA 树**首次访问可能为空，需重试**（本次 OTA 验证实际遇到）。
    版本号元素是 `Button Name='vX.Y.Z'`（InvokePattern 可用），更新条按钮「下载并安装」用码位构造匹配。
15. **成对计数器只写了半边**（ActiveGuard 只在 Drop 减 1，+1 散落在 spawn 处）：救援连接全程不进
    active_workers → 增益判定 workers_now 恒等于基线 → 击杀开关从未触发；而旧 hits==3 断言恰被
    512KiB 窗口下限兜底掩盖，双重视而不见（踩坑 #13 的又一实例，由可观测性 stats 断言暴露）。
    教训：**计数型机制的自证测试要断言计数器本身，不要拿下游副作用（请求数/时长）当代理指标**——
    代理指标可能被其它机制（窗口下限/预算）兜底，测了也不背书；拆分提交时用【回退其余文件→只留修复→
    全量跑绿→提交→还原】的流程验证中间态。
16. **Vue 模板里 `@click="submit"` 会把 PointerEvent 当首个参数传给 `submit(force)`**：`force` 被事件对象
    顶成 truthy，重复 URL 检测被静默跳过。必须写 `@click="submit()"`；凡"带参数的提交/确认"处理函数，
    模板里都要显式调用，不要裸绑函数名。
17. **增益验证窗口与再发布冷却只隔 1 秒**：判定由 300ms 心跳驱动，`MissedTickBehavior::Delay` 会让迟到的
    心跳顺延；慢机器/CI 上判定可能晚于 6s 冷却，第二波无效救援抢先发布（`hits==3` 类断言随机抖）。修复：
    `try_publish_rescue` 在 `pending_arm`/`armed` 期间一律拒发，一波出结论再发下一波，冷却退化为纯节奏参数。
    另：GitHub job 日志需鉴权才能取，匿名只能看注解/产物；CI 失败时必须自动注解失败用例名并上传日志，
    否则只能靠猜（v0.3.14 窗口期 macOS 连续 3 次失败就吃了这个亏）。
18. **“只探一次/只加不清”的会话缓存，遇“任务能回到同一状态”的流程必然过期**：完成态文件存在性
    探测每会话每任务只跑一次，`missingFiles` 只加不清——文件被外部删除后即使重新下载成功，
    打开/所在文件夹/另存为仍置灰（tooltip 仍是“文件已不存在”）。修复：标记 missing 的 id 在
    任务再次进入完成态时重探，确认存在即从集合移除；watch 改按 id:status 对触发。教训：
    **会话级缓存的生命周期必须覆盖状态机里所有能回到原状态的路径，或干脆以“可逆事件”为准重算。**
19. **所有者硬失败后，已完工的空闲 worker 会永久等窗，任务永远无法 join**：`run_chunk_worker` 的
    空闲轮询只看 `has_unfinished()`/击杀开关，失败分片永远未完 → 其它 worker 停在 250ms 轮询，
    `join handles` 前死锁（存量缺陷，cf-mitigated 集成测试首次踩中）。修复：`SharedCtx.hard_failure`
    标志——属主非取消类失败时置位，空闲 worker 看到即退；救援连接的吸收型失败不算硬失败。教训：
    **多 worker 协作任务的“退出条件”必须包含同伴失败路径，不能只看工作是否还有剩余。**
20. **给“入口”加条件时，必须同步盘点所有入口**：`ea604a7`（v0.3.0）把新建面板渲染条件从
    `showAdd` 改成 `showAdd && addQueue.length`（为深链队列服务），却没有给手动「新建下载」按钮
    补入队逻辑——按钮自 v0.3.0 起静默失效 7 个版本才被用户真机撞上。一直没暴露是因为任务多经
    深链/扩展添加，且 App 级测试只点过 i18n 与文件操作按钮。教训：①改共享状态（`showAdd`）的
    约束时，grep 所有写入点逐个适配；②UI 主入口（顶栏主按钮）必须有直接点击的组件级回归测试，
    不能只测从深链进来的路径。
21. **`v-else` 只认紧邻的上一个 `v-if`，中间插一层就静默改义**：空状态原本是列表的 `v-else`（条件 `list.length`），
    后来在两者之间插入了「文件操作失败」提示条（`v-if="opError"`，`8eed821`），空状态就变成「没报错就显示」，
    与任务数量无关——有 3 个任务时“还没有下载任务”照旧出现在列表下方（v0.3.13~v0.3.16）。教训：
    **列表/空态这类成对模板用显式条件（`v-if="!list.length"`）而不是 `v-else`**；在成对结构之间插新元素前，
    先确认没有 `v-else` 会被“截胡”。测试上：只测“空列表有空状态”不够，必须反向测“有任务时无空状态”。
22. **把第三方镜像写进发布产物，等于让所有已安装版本的 OTA 共享同一个单点**：`latest.json` 的平台
    URL 全被前缀成 `https://ghfast.top/https://github.com/…`，而检查更新还有第二个直链 endpoint 兜底
    ——于是用户看到的是「能发现新版本、一点下载立刻失败」。2026-12-17 晚 ghfast.top 在 `.top` 注册局
    层面变为 **NXDOMAIN**（阿里 DoH 权威 Status=3；223.5.5.5 / 8.8.8.8 / 路由器 DNS 一致复现），
    0.3.16 → 0.3.17 的 OTA 报 `error sending request for url (https://ghfast.top/…)`。教训：
    ①**发布产物里不放会死的第三方域名**，镜像只能是发版时的显式开关（`BLITZDL_UPDATE_URL_BASE`）；
    ②检查链路有兜底 ≠ 下载有兜底，manifest 里的 URL 是唯一真源；③同夜实测 gh-proxy.com 404、
    ghproxy.net / gh.llkk.cc / github.moeyy.xyz 25s 超时、ghproxy.cc TLS 失败、hub.gitmirror.com
    NXDOMAIN、homeboyc.cn 403——**「换一个镜像」不构成修复**；④失败横幅必须给「重试 + 手动下载」，
    不能 5 秒自动消失只留一条截断 URL（v0.3.18 已改）。
23. **「先取消再征询」的合作方一定会丢用户数据**：扩展在 `downloads.onCreated` 里先把浏览器下载
    `cancel` + `erase`，再打开 `blitzdl://` 让 Chrome 弹「此站点正在尝试打开 BlitzDL」——而**那个弹窗的
    结果扩展拿不到**（无事件、无回调）。用户点「取消」，下载已经被抹掉，既没进应用也没留在浏览器
    （≤ v0.3.18，2026-12-18 用户真机反馈）。教训：①**只有在对方明确接受之后，才能销毁本地那份**——
    不确定就先别动；②自定义协议弹窗是单向广播，需要回执就得换通道（本地回环 / native messaging）；
    ③顺带查出文档承诺的「按住 Alt 走浏览器」从未实现（后台拿不到键盘状态）——**没实现的承诺比没有更糟**，
    现已做成默认关闭的可选旁路（content script 记录 Alt+click，按需申请权限）。

## 后续计划（按优先级，含 2026-12-13 竞品调研产出排期）

> 调研背景：对照某 GPL-3.0 开源下载器（Python/Qt，25.5k Star），仅借鉴设计思路与参数，
> 不复制代码（许可不兼容）。**项目文档与报告中一律不出现竞品产品名与仓库地址**
> （用户 2026-12-13 定）；报告：`G:\TeleAgent-WorkSpace\竞品下载器调研报告-20261213.html`。

| 排期 | 优先级 | 项 | 说明 | 估算 |
| --- | --- | --- | --- | --- |
| 一期 | ~~**P0**~~ 已完成（v0.3.13 已发版） | 下载完成操作：打开 / 打开所在文件夹 / 另存为 + 删除下拉（用户 2026-12-13 定） | **已发版**（提交 8eed821）：含右键状态化菜单与文件缺失置灰，详见下方「已完成」条目。 | — |
| 一期 | ~~**P0**~~ 已完成（v0.3.14 已发版） | 救援策略升级：动态再切分 + 增益验证 + 空片并吞 | **已发版**（提交 6161b39）：窗口下限 512 KiB、每分片窗口预算 3、`RESCUE_REPUBLISH_SECS=6`、增益判定 `rescue_gain_ok`（速度增幅 ≥0.8×连接增幅，否则任务级停发）、500ms 窗口化 EMA、空闲 worker 轮询等窗、零字节失败静默并吞、救援并发上限=线程数、发布自共享游标+认领重定基。详见下方「已完成」条目。 | — |
| 一期 | **P0** | 完成任务「重新下载」按钮（用户 2026-12-13 定） | 已实现（6e67e9c，待发版）：完成态新增 ⟳ 按钮，`redownload_task` 以 `try_resume=false` 全新重下（忽略旧 sidecar/残留文件），文件被外部删除后无需先删任务即可重取；右键菜单同项。文件缺失时该按钮不受置灰限制。已随 v0.3.14 发版。 | 0.5 天 |
| 一期 | ~~**P0**~~ 已完成（v0.3.15 已发版） | 重复 URL 检测（用户 2026-12-13 需求） | 新建下载时按下载地址精确匹配历史任务：命中则弹确认条（当前状态 + 文件是否存在 + 输出路径），主按钮按状态给出「重新下载（完成态）/继续下载（暂停/失败态）/定位（进行中）」，另有「仍要新建/取消」；主动作完成后关闭面板并滚动高亮定位到该任务卡。详见下方「已完成」条目。 | — |
| 一期 | ~~**P0**~~ 已完成（v0.3.15 已发版） | 失败可观测性：重试计数与救援过程进任务详情/日志 | **已实现**（f571bec+5907755+ebaea92）：TaskStats/EngineStats 随 Progress 事件上报（retries / rescuePublished / rescueHits / accelDisabled），TaskInfo 增 4 字段（serde default 兼容旧快照），任务卡 stats 行诊断片段（非零才显示）+ tooltip，失败日志附摘要；HLS 分段重试同一计数。详见下方「已完成」条目。 | — |
| 一期 | ~~**P2**~~ 已完成（v0.3.15 已发版） | 换源续传（relink） | 任务中途换 URL：新资源支持 Range 且文件大小一致才允许，进度原样保留；与镜像切换天然契合。CLI `--relink-url` + GUI 右键菜单/弹窗已落地，详见「已完成」。 | — |
| 一期 | ~~**P2**~~ 已完成（v0.3.15 已发版） | 保留服务器 mtime + 识别 `cf-mitigated` | 完成后按 `Last-Modified` 设置本地文件时间：全局默认（settings.json）+ 每任务三态（None 跟随全局）+ CLI `--keep-mtime`；`cf-mitigated: challenge` 五处识别判永久错误不烧重试，只识别不绕过。 | — |
| 二期 | **P0** | 扩展升级：媒体嗅探 + 请求头透传 + 回环桥 | 用户感知最强。MV3 三段脚本（MAIN world 探针抓 fetch/XHR/媒体地址 + 页面浮层 + 媒体列表侧栏）；桌面端回环 WS + 配对令牌 + 端口探测，把页面请求头（Cookie/Referer/UA）随任务提交，登录态可继承；保留深链作降级路径。风险：权限扩张需重走商店/侧载说明，Cookie 属敏感数据须隐私声明与日志脱敏。 | 3~5 天 |
| 二期 | **P1** | 直播流录制（无 ENDLIST 的 HLS） | 借竞品路线：自研解析已有（master/AES-128/fMP4），下载执行交给托管 N_m3u8DL-RE（MIT），live 用 `--live-real-time-merge/--live-wait-time/--live-record-limit` 参数 + 正则读进度；先抽通用 `ManagedBinary`（复用 ytdlp.rs 机制）再接入；VOD 路径零回归。需 mock 直播源（本地起无 ENDLIST 滚动 m3u8）验证。 | 4~6 天 |
| 二期 | **P1** | 增量更新（hdiffpatch） | 0.7~1.2 MB 补丁 vs 全量包（本机 OTA 实测 86s）；发布同时产出全量 + hdiff；客户端验签 latest.json 后打补丁并二次校验哈希签名，失败回落全量。**补丁不得绕过签名校验**。 | 2~3 天 |
| 三期 | **P2** | 站点镜像/预置头规则表 | 按 host 匹配 UA/请求头预置（如百度网盘客户端 UA）；先做"下载镜像"再谈"加速探测"。 | 2 天 |
| 三期 | **P2** | 校验算法扩展 + 命名冲突队列 | 校验从 MD5/SHA1/SHA256 扩到 sha512/blake2，支持"反查算法"（给定 hash 自动试出算法）；同名文件排队改名不静默覆盖。 | 1~2 天 |
| 三期 | 低 | 通用托管二进制层（ManagedBinary） | 抽象 ytdlp.rs 的"下载/缓存/版本探测"为通用层，为直播引擎（N_m3u8DL-RE）与未来 ffmpeg 铺路；若直播项落地则提前。 | 1 天 |
| 按需 | 中 | Edge 加载项商店上架 | 需开发者账号 + 描述/权限说明/隐私声明，审核 1~7 天；用户已定"后续再说"。若做扩展升级（二期 P0），商店材料里的权限/隐私声明可与隐私敏感权限一并整理。 | — |
| 按需 | 中 | Windows Authenticode 证书 | OV 约 1000~2000 元/年 + 身份审核；解决首次安装 SmartScreen，不影响更新。用户决策项。 | — |
| 按需 | 低 | Torrent / Metalink | 借助外部工具（竞品用 libtorrent/Kelpie 皆为"托管二进制 + 最小 UI"路线，不自研进 core）。 | — |
| 不做 | — | 协议插件化 / aria2 RPC / TLS 指纹模拟 | 插件化只有多引擎落地才有意义（竞品自己 API 也未公开）；aria2 兼容面在竞品也只有 4 个方法；Rust 指纹库 `rquest` 在 crates.io 4.x~5.x 全部 yanked，不引入。 | — |
| 忽略 | — | GitHub Pages 部署空转 | gh-pages 只当扩展文件 CDN 用；Pages 构建每 push 跑一次但无害。 | — |

> 一期全部完成后合走一个功能版（按发版 SOP）；二期两项（扩展升级、直播录制）体量大，各自单独发版。

**逐项借鉴边界（对应报告 03~10 节，落地时照此执行）：**

| 借鉴项 | 取什么（规格/思路） | 不取什么 | 上游许可与做法 |
| --- | --- | --- | --- |
| 救援策略（动态再切分/增益验证/空片并吞） | 判据与阈值（下限 512 KiB、波动 <15%、速度增幅 <0.8×连接增幅即关）、"未开始即失败则并吞"的语义 | 不搬 `http_pack/task.py` 的类结构与命名 | GPL-3.0 → 只写规格，在 `engine.rs` 按本地 `ChunkState`/`RescueWindow` 模型重写 |
| 失败可观测性 | 展示"重试次数/救援命中/加速判定"的位置与文案语义 | 不搬其 UI 卡片代码 | GPL-3.0 → 只取信息项设计 |
| 换源续传 relink | "同尺寸 + 支持 Range 才允许换源、进度保留"的校验顺序 | 不搬 `relink()` 实现 | GPL-3.0 → 在 `manager.rs` 自写校验 |
| 保留 mtime / cf-mitigated | 两个行为点（`Last-Modified` 回写、`cf-mitigated` 判永久错误） | — | 行为通用，无代码依赖 |
| 扩展桥（探针/回环 WS/令牌/头透传） | 三段脚本分工、候选端口 + 配对令牌模型、请求头随任务提交、CSP 只放行回环 | 不搬 `desktop-bridge.ts` / `browser_service.py` | GPL-3.0 → 规格重写；端口/令牌机制属通用工程模式，可自由实现 |
| 直播录制 | "托管二进制 + live 参数组合 + 正则读进度"的整体路线；参数项清单 | 不搬其 `m3u8_pack` 解析器代码 | 引擎用 **N_m3u8DL-RE（MIT）**，以"调用"方式引入并在 README 署名 |
| 增量更新 | "全量 + hdiff 双轨、补丁后二次校验、失败回落"的流程 | 不搬其发布脚本 | **hdiffpatch（MIT）**，可直接引依赖/工具，保留许可声明 |
| 站点镜像/预置头 | 按 host 匹配 UA/头 的规则形态 | 不搬 github/huggingface pack 代码 | GPL-3.0 → 规则表自建 |
| 校验算法扩展 | "给定 hash 反查算法"的体验点 | — | 行为通用 |

> 判断口径：**"能不能抄"取决于上游许可，不取决于"改动多少"**。GPL 项目一律只提炼规格；MIT/Apache 项目才允许参考代码，且必须保留声明。拿不准时先问用户。

### 二期开工方案（2026-12-14 规划，未开工，顺序待用户拍板）

> 本方案只做规划，未改任何代码。所有"代码位置"均已核对当前 main（`88eb0dd`）。

#### 0. 现状核对（规划依据）

| 事实 | 位置 | 对二期的影响 |
| --- | --- | --- |
| 每任务 UA / 请求头链路**已通** | `AddTaskArgs{user_agent, headers}`（lib.rs）→ `DownloadOptions{headers, user_agent}`（engine.rs:303-305）→ `store.rs` 快照持久化与重建 → `AddTaskPanel.vue` 已有双输入框 | **扩展桥无需改 core**，只需把页面请求头塞进现有参数 |
| 扩展现状极简 | `manifest.json` 仅 `downloads`+`storage` 权限，无 host_permissions / content script / webRequest；`background.js` 只有 `downloads.onCreated` → 深链 | 捕获层与传输层都要新建 |
| 深链已成型可降级 | `parse_deep_link_url` / `emit_deep_link` / `take_deep_link` + 单实例回调 | WS 不通时保留深链路径，用户无感 |
| HLS 显式拒绝直播 | `hls.rs:199` 解析 ENDLIST，`hls.rs:300` 返回 "live stream detected … only VOD is supported" | 直播需外部引擎或扩展滚动词法解析 |
| 托管二进制模式可抽层 | `ytdlp.rs` 的 `binary_dir()` / `binary_name()` / `ensure_binary()` / `download_managed()`（PATH 优先 → 官方源下载到 `%LOCALAPPDATA%\blitzdl\bin`） | 直播引擎与 hdiffpatch 均可复用 |
| 更新链路 | `tauri-plugin-updater` + 单 endpoint（GitHub 直链）+ 三平台 `.sig`；`latest.json` 由 `.github/scripts/gen-latest-json.py` 生成，**默认直链**，镜像仅在发版时用 `BLITZDL_UPDATE_URL_BASE` 显式开启（踩坑 #22） | 增量更新需在此之上加"补丁"轨，不得绕过签名；不要往 manifest 里写第三方镜像域名 |
| 发布流水线 | `release.yml`：`cli`(5 平台) / `extension` / `desktop`(3 平台) / `release`(`needs` 三者)；Flatten 白名单含 `*.sig` | 新增 `.hdiff` 需同步改白名单（踩坑 #2 同类） |

#### A. 扩展桥（P0，3~5 天）

**目标**：用户在网页里点下载/看到媒体地址 → 桌面端收到「待接管」候选（带页面请求头）→ 一键接管并继承登录态。
**验收**：① 需登录的直链站点可续传成功（Cookie/Referer 生效）；② 未授权 token 的本地连接一律 401；③ 扩展关闭嗅探时零权限、零连接、零日志；④ 断线后 30s 内自动重连；⑤ WS 不可用时深链仍能预填任务。

**技术方案（四段）**

1. **捕获层（扩展，1~1.5 天）**
   - `permissions` 增 `webRequest`（MV3 只读观测），`optional_host_permissions: ["*://*/*"]`——**默认不申请**，用户在 popup 打开「媒体嗅探」时 `chrome.permissions.request`，关闭即 `permissions.remove`（降低商店审核与用户观感风险）。
   - `chrome.webRequest.onBeforeSendHeaders` 观测请求，按 URL 特征（`.mp4/.m3u8/.flv/.mkv/.zip/.pdf/…`，规则表可配）与 `Content-Type` 识别候选；只保留白名单头（`Referer/User-Agent/Cookie/Authorization/Origin`），写入 **SW 内存环形缓冲（≤50 条，不落 storage、不写日志）**。
   - 页面浮层用 ISOLATED content script（`chrome.runtime.sendMessage` 回 SW）；MAIN world 探针**只在检测到 `blob:` / MSE 播放**时使用，用于提示「该站为分片流，建议走直播/HLS 捕获」而非抓 blob 内容（MSE 无法直取，避免误导）。
2. **传输层（1 天）**
   - 端口：`[47615..47624]` 顺序探测，首个成功写入 `storage.local`，后续优先复用。
   - 配对：桌面端设置页展示 6 位配对码；用户粘一次到扩展 → 存 `storage.local`；桌面端持久化到 `settings.json`（token + 允许的扩展 ID `dpmihmfoalenmdodnpkapinocedodcpl`）。
   - 重连：指数退避 1s→30s；`chrome.alarms` 保活（MV3 SW 30s 空闲回收）；握手失败不重试轰炸（上限 5 次后提示用户重新配对）。
3. **桌面接收层（0.5~1 天）**
   - 新增回环 WS 服务（tokio 原生，**只 bind `127.0.0.1`**）；校验 `Origin == chrome-extension://dpmihmfoalenmdodnpkapinocedodcpl` **且** token 匹配，否则 401 并断开；不设 CORS 通配。
   - `ext-offer` 事件 → 前端「待接管」面板（复用重复 URL 检测的确认条样式）；用户点接管后走现有 `add_task`（`user_agent`/`headers` 原样透传），**不自动开始下载**。
4. **UI 与降级（1 天）**
   - 顶部连接状态点 + 待接管计数；候选列表（文件名/大小/类型/来源站点）支持多选批量接管；设置页：配对码、端口、权限指引；popup 内「用深链发送」按钮作降级。

**测试与回归**：前端 vitest（候选列表、去重、批量、配对码错误提示）；Rust（token 校验、Origin 校验、端口占用回退、超大 payload 拒绝）；扩展手测清单（Chrome + Edge 各一轮：普通直链 / 需登录站点 / 断线重连 / 关闭嗅探后不再拦）。

**风险与回退**：权限扩张 → 按需申请 + 默认关；Cookie 敏感 → 见决策 Q2；WS 被安全软件拦截 → 深链降级；**独立发 v0.4.0**，出问题可一键关闭「扩展桥」开关回退纯深链。

#### B. 增量更新（P1，~~2.5~3.5 天~~ 已判"不做"，见 B1 结论）

**B1 前置实验结论（2026-12-26 已执行）**：离线用 v0.3.18 / v0.3.19 两个 Windows NSIS 安装包跑 `hdiffz -s-64` 与 `-WD`：
- 补丁体积 2,898,803 B（`-s-64`）/ 2,898,873 B（`-WD`），全量 2,951,498 B，**占比 98.2%**。
- 判据 >25% 直接销项 → **增量更新（对 NSIS 安装包做差分）这一项判"不做"**。
- 根因：NSIS 安装包是自解压压缩归档，payload 熵高不可复用，差分几乎等于全量；`-s-64` 与 `-WD` 结果一致，非参数问题。
- 实验产物：`.temp/patch_0318_0319.hdiff`、`.temp/patch_wd.hdiff`（不入库）。

**增量更新替代方案（待用户确认后再应用，记录备查）**：
1. **解包本体差分**：对解压后的应用本体（exe + WebView 资源）做差分再重打包，而非对 NSIS 安装包差分。差分包解压出来的文件做增量更新。复杂度高于原 B2（自研解包→差分→重打包流水线），NSIS 重打包有签名/哈希一致性风险。
2. **发布侧差分文件规则**（若采用任一增量方案）：`release.yml` 改脚本，默认只发布本次版本与上一版本的差分文件；batch 差分文件命名规则 `patch_X.Y.Z_X.Y.Z`（如 `patch_0.3.17_0.3.18` 表示 v0.3.17→v0.3.18）。**此项待增量更新方式确定后再应用。**

**B2 落地（2~2.5 天，仅在 B1 通过后）**
- 发布侧：`release.yml` 增加 step —— 取上一版 tag 的同名 installer 作基准生成 `<target>.hdiff`，并用同一 minisign 私钥签出 `.hdiff.sig`；Flatten 白名单加 `*.hdiff` `*.hdiff.sig`；`gen-latest-json.py` 增 `patch: {url, sig, size, base_version}` 字段。
- 客户端：验 `latest.json`（现有签名）→ 下载 `.hdiff` → 校验 `.hdiff.sig` → 用缓存基准应用 → **对产物做全量包 minisign 校验（关键：补丁产物必须用全量签名背书，否则补丁可伪造）** → 安装；任一环节失败（含基准缺失/哈希不符）**静默回退全量**并记日志。
- 缓存策略：`%LOCALAPPDATA%\top.sogrey.blitzdl\updates\<version>\*.exe`，只留最近 2 版，超限清理。
- 工具引入：hdiffpatch（MIT）以**托管二进制 + 进程调用**优先（复用 S0 的 ManagedBinary），不静态链接 C++ 源码；README/NOTICE 与设置页「第三方组件」署名。

**验收**：连续两版实测——补丁路径耗时/流量显著低于全量（记录对比）；人为破坏补丁 → 自动回退全量并成功；基准缺失 → 直接全量。

#### C. 直播流录制（P1，5~7 天，含 S0 前置）

**S0 托管二进制抽层（1 天，C/B2 共用前置，不单独发版）**：把 `ytdlp.rs` 的 `binary_dir` / 名称映射 / PATH 优先 / `download_managed` 抽到 `crates/blitzdl-core/src/managed.rs`，`ytdlp` 改为调用方；现有 yt-dlp 用例迁移后必须全绿（这是纯重构，行为零变化）。

**C1 引擎接入（2 天）**：托管 N_m3u8DL-RE（MIT，Windows/Linux/macOS 单文件），命令形如
`N_m3u8DL-RE <m3u8> --save-dir <dir> --save-name <name> --live-real-time-merge --live-wait-time 5 --live-record-limit 01:00:00 --tmp-dir <tmp> --header "Cookie: …"`；
进度用 stdout 正则解析（**具体字段需实测确认**，不预设格式）；取消走 `taskkill /T /F`（Windows）/ 进程组 kill，确保 ffmpeg 子进程一起收。
**C2 前置依赖（0.5 天）**：合并需 ffmpeg → 检测顺序 PATH → 设置项自定义路径 → 未装时提示并可选「仅录分片不合并」。
**C3 桌面 UI（1 天）**：直播间任务卡显示「已录时长 / 分片数 / 已写入大小」，录制上限可配（默认 1h），完成后转为普通完成态（可播放/定位）。
**C4 测试与回归（1 天）**：本地 mock 直播源（无 ENDLIST 滚动 m3u8，每 2s 追一片、10 分钟切窗）验证：持续追片、到达 limit 自动停、取消能彻底清理 tmp、产物可播；**VOD 路径零回归**（现有 HLS 用例全绿）。

**风险与边界**：加密流仅支持 AES-128，**DRM（Widevine/FairPlay）明确不支持并给出可读错误**；站点鉴权靠透传 Cookie；长时任务磁盘增长需预估提示；N_m3u8DL-RE 体积与许可必须写入 README 与设置页。

#### D. 推荐排期（建议，最终由用户定）

| 顺序 | 阶段 | 内容 | 估算 | 发版切分 |
| --- | --- | --- | --- | --- |
| 1 | B1 | 补丁体积实验（先定增量更新生死） | 0.5 天 | 不发版 |
| 2 | A | 扩展桥（用户感知最强） | 3~5 天 | **v0.4.0 单独发** |
| 3 | S0 | 托管二进制抽层（纯重构） | 1 天 | 不单独发 |
| 4 | C | 直播流录制 | 4~6 天 | v0.5.0 |
| 5 | ~~B2~~ | ~~增量更新落地~~ → **B1 判"不做"（对 NSIS 安装包差分 98.2%）；替代方案（解包本体差分）待确认** | ~~2~2.5 天~~ | — |

**排序理由**：B1 最便宜但决定一整项的存废，先做；A 决定产品观感，紧随；S0 是 C/B2 的公共前置，做在 C 之前；B2 只有在"客户端已缓存旧包"之后才产生价值，天然该最后做。

#### E. 待用户确认的四个决策

1. **二期顺序**：按 D 的建议（B1 → A → S0 → C → B2），还是先 A、把 C 提到 B2 之前/之后的其他组合？
2. **Cookie 落盘策略**（安全关键）：`tasks.json` 现为明文存 headers。选项 ① 含 `Cookie` 的头在快照中以 `[redacted]` 存，重启续传时提示重新接管（最安全，但断了"重启即续传"体验）；② 用 DPAPI（Windows）/钥匙串加密 headers 落盘（体验好，多平台各写一套）；③ 维持明文但在设置页明示（不推荐）。
3. **扩展权限姿态**：按需申请全站权限（推荐，默认关）还是限定域名白名单（更保守但用户要手工加站）？
4. **直播引擎引入**：确认"托管 N_m3u8DL-RE 二进制"路线与随之的体积/许可署名方案。

#### F. 下载协议支持（用户需求，2026-12-27 记入开发计划）

**当前支持**：`http://` / `https://`（前端 URL 校验 + 后端 reqwest HTTP 多线程）、`thunder://`（2026-12-27 已接入，纯前端 Base64 解码为 http(s) 地址，后端零改动）。

**迅雷五类协议支持现状与排期**：

| 协议 | 现状 | 可行性 | 排期 |
| --- | --- | --- | --- |
| `http://` / `https://` | 已支持 | — | — |
| `thunder://` | **已接入**（`c91cf10`） | 纯前端 Base64 解码 | — |
| `ftp://` | 不支持 | 中等——reqwest 不支持 FTP，需独立 FTP 客户端栈 + REST 断点续传；FTP 服务器常限并发，多线程收益有限；鉴权需 UI | **单独排期，暂不开发** |
| `ed2k://` | 不支持 | 高——需 eDonkey 网络栈（源发现/分块/校验），格式 `ed2k://\|file\|名\|大小\|32位哈希\|/` | **单独排期，暂不开发** |
| `magnet:?xt=urn:btih:` | 不支持 | 高——需 BitTorrent 栈（tracker/DHT/做种） | **单独排期，暂不开发** |

**排期原则**：ftp/ed2k/magnet 各需独立协议栈，不混入多线程下载器主路径；各自评估后单独排期，互不阻塞。当前不开发，仅记入计划待后续决策。


**迅雷五类协议支持现状与计划**：

| 协议 | 现状 | 可行性 | 计划 |
| --- | --- | --- | --- |
| `http://` / `https://` | 已支持 | — | — |
| `thunder://` | 不支持 | **简单**（Base64 解码后即 HTTP 地址） | **可立即做**：前端粘贴 thunder:// 时解码（`thunder://` + Base64(`AA`+URL+`ZZ`)，去 AA/ZZ 前缀）替换为 http(s) 地址再走现有流程；后端无需改 |
| `ftp://` | 不支持 | 中等（需 FTP 客户端栈，reqwest 不支持 FTP） | 后续：引入 `ftpd`/`surf` 等 FTP 库或子进程；鉴权（匿名/账号）需 UI |
| `ed2k://` | 不支持 | 高（需 eDonkey 网络栈：源发现/分块/校验） | 后续：独立 crate 或子进程（mlDonkey/amule 风格）；格式 `ed2k://|file|名|大小|32位哈希|/` |
| `magnet:?xt=urn:btih:` | 不支持 | 高（需 BitTorrent 栈：tracker/DHT/做种） | 后续：独立 BT 引擎或子进程（libtorrent 风格） |

**优先级建议**：thunder:// 最便宜（纯前端解码，0 天后端），可随下一版带上；ftp/ed2k/magnet 各需独立协议栈，建议各自评估后单独排期，不混入多线程下载器主路径。

> 已完成（2026-12-14）：**一期 P2 收口：换源续传 relink + 保留服务器 mtime + cf-mitigated 识别**
> （ad15523 core/cli + 38743eb desktop，待随 v0.3.15 发版）。换源续传：暂停/失败任务切换到同一文件
> 镜像，新源须 Range 且大小完全一致；core 用 `allow_validator_change` 只在显式换源时放行 If-Range
> 一致性（其余采纳条件不变），manager.relink_task 拒绝大小不一致/无 Range/大小未知/进行中；
> CLI `--resume META --relink-url URL`；GUI 右键菜单 + RelinkDialog 预检弹窗。保留 mtime：
> `preserve_mtime` 三态（None 跟随全局默认，settings.json 持久化；Some 覆盖），finalize 后
> `File::set_modified`（零新依赖，httpdate 解析）；新建面板三态单选 + CLI `--keep-mtime`；HLS 不设。
> cf-mitigated：probe/分块/单流/HLS playlist/segment 五处识别 `challenge`，永久错误
> `Error::BlockedByChallenge` 不烧重试预算；只识别不绕过（合规底线，与 web_fetch 同一决策）。
> 附带修复存量死锁：所有者硬失败后空闲 worker 永久等窗（踩坑 #19）。测试：Rust 77→86、前端 114→120。
> 真机验证随 v0.3.15。

> 已完成（2026-12-19，**已发 v0.3.19**）：**扩展交接改为本地回环，取消/应用未运行
> 一律回退浏览器下载**（用户真机反馈：点下载 → 协议弹窗点「取消」→ 浏览器下载已被取消，文件丢失）。
> 根因见踩坑 #23：旧实现先 `cancel+erase` 再弹协议确认，而弹窗结果扩展不可见。
> 落地：①应用新增 `handoff.rs`——绑 `127.0.0.1:39100..39109`（首个空闲端口）的极简 HTTP 服务，
> `GET /ping` 健康检查、`POST /add` 收 `{"url"}` 后复用 `emit_deep_link`（show/unminimize/focus + 预填面板）；
> 只接受 `Origin: chrome-extension://dpmihm…`（无 Origin 的本地调用放行），仅 http(s)，请求行/头数/body 全部限长；
> ②扩展 `background.js` 改为**先问再动**：`POST /add` 得 200 才 `cancel+erase`，否则一行代码都不碰浏览器下载
> （并记录「BlitzDL 未运行，浏览器下载」）；取消后还会 `search` 复查，已下载完成的不再取消；
> ③协议弹窗路径彻底移除（`blitzdl://` 仍留冷启动），日志按 handed/browser/alt/late 四种结果展示；
> ④**Alt 旁路真实现**（此前 popup 与 README 承诺过但从未实现）：popup 勾选后申请「读取网页」可选权限 +
> `scripting.registerContentScripts` 注入 `alt.js`，只记录 Alt+click/Alt+Enter 时间戳，默认关闭；
> ⑤扩展 manifest 增 `host_permissions: http://127.0.0.1/*`、`optional_host_permissions` 全站、`scripting` 权限，
> 随包 resources 增补 `alt.js`。测试：`handoff` 新增 7 例（含真实 socket 与 `start()` 端到端），
> 桌面端 9→16 例；前端未动。
> **真机验证（2026-12-19）：通过**——先本机打包 0.3.19 安装到 `F:\AI\BlitzDL`（FileVersion 0.3.19，
> 静默安装 /S /D），日志见「扩展回环桥监听 127.0.0.1:39100」；Edge 扩展重新加载后点下载链接，
> 应用直接弹预填面板、无协议窗、浏览器不再吞下载。教训补充：验证时曾误用安装版 0.3.16 测试，
> 旧构建没有桥，表现为“扩展默默回退浏览器下载”——**验证环境版本必须先核对（日志里有没有那行监听）**；
> 另：dev 构建与安装版共单实例，安装版开着时 dev 会直接退出。
> 仍未验：应用退出后点击是否走浏览器（设计上必然）、Alt 旁路实际点击、企业安全软件拦端口场景。

> 已完成（2026-12-17）：**更新下载失败（用户真机反馈：点「下载并安装」报 `error sending request`）**。
> 根因：发布产物把安装包 URL 前缀成 `ghfast.top` 镜像，该域名当日在注册局层面变为 NXDOMAIN
> （踩坑 #22），与用户网络无关；检查更新靠第二个直链 endpoint 仍能查到版本，所以表象是“能查不能下”。
> 修复（v0.3.18）：`gen-latest-json.py` 默认输出 GitHub 直链、镜像降级为 `BLITZDL_UPDATE_URL_BASE`
> 显式开启；`tauri.conf.json` 检查端点只留直链；扩展强制安装的 `update.xml`（`lib.rs` +
> gh-pages）同步改直链并随 0.3.18 重打 CRX（扩展 ID 校验一致，gh-pages `48f6c6d`）；更新失败
> 横幅不再 5 秒自动关闭，按失败阶段区分「重试」（重跑同一步）与「手动下载」（新增
> `open_releases_page` 命令拉起 Release 页）。测试：前端 123→128（4 例失败兜底 + 1 例命令调用），
> vue-tsc 零错误，Rust 86 例不变。附带：用户当前 0.3.16 的安装包已代为下载并核对 SHA256
> （`e412f876…`，与 Release `SHA256SUMS.txt` 一致）。

> 已完成（2026-12-15）：**有任务却仍显示「还没有下载任务」空状态（用户真机反馈，本地已修、未推送未发版）**。
> 根因：空状态用的是 `v-else`，而它与列表（`v-if="list.length"`）之间在 `8eed821`（v0.3.13）插入了
> 「文件操作失败」提示条（`v-if="opError"`）——Vue 的 `v-else` 只认紧邻的上一个 `v-if`，于是空状态变成
> “没有 opError 就显示”，与任务数量无关（踩坑 #21）。修复：改为显式 `v-if="!list.length"`，并在模板里
> 留注释说明为何不能用 `v-else`。测试：App.test 新增 1 例（有任务时 `.empty` 必须不存在），前端 122→123，
> vue-tsc 零错误。按用户要求**只本地提交**，不推送、不发版，累计到下个功能版。

> 已完成（2026-12-14）：**使用文档上线 Wiki**（9 页 + 侧边栏导航，wiki 仓库 `f126d28`）：首页 / 安装 / 快速上手 / 下载功能详解 / 视频与 HLS / 浏览器扩展 / CLI 手册 / 常见问题 / 架构与开发，全部中文，内容只写已实现能力（直播录制、Edge 商店标注规划中，DRM 与 Cloudflare 挑战标注不绕过，扩展标注不传 Cookie）。注意 GitHub 机制：wiki 必须先网页建首页才能 clone/push（无 API 可用）。内容源 `.temp/wiki/`，克隆 `.temp/wiki-repo/`。README 中英双语已加入 Wiki 入口。

> 已完成（2026-12-14）：**二期开工方案规划入档**（仅规划，未动代码）。现状核对发现每任务
> UA/请求头链路已通（AddTaskArgs→DownloadOptions→store→面板），扩展桥无需改 core；hdiff 补丁
> 必须有基准文件而客户端不缓存安装包，增量更新首次上线后第一版仍走全量。方案含 B1 补丁体积
> 前置实验（≤15% 才做）、扩展桥四段拆解、托管二进制抽层 S0、直播录制与回退判据，及 4 项待
> 用户拍板的决策（顺序/Cookie 落盘/扩展权限姿态/直播引擎）。详见「二期开工方案」节。

> 已完成（2026-12-14）：**手动「新建下载」按钮无效（用户真机反馈，待随 v0.3.16 发版）**。
> 根因：`ea604a7`（v0.3.0）为深链队列把面板渲染条件改为 `showAdd && addQueue.length`，
> 但按钮仍是 `@click="showAdd = true"` 不入队——手动点击时队列恒空，面板永不渲染（存量回归，
> 踩坑 #20）。修复：新增 `openAdd()` 压入空串哨兵（`openAddWith` 有 `!url` 守卫，深链 URL 永不
> 为空，两入口天然区分），按钮改 `@click="openAdd()"`（显式调用，踩坑 #16）；AddTaskPanel 零改动
> （`initialUrl` 本就默认 ""，即队列化之前的手动行为）；深链与手动共存顺带修好（手动面板开着时
> 来深链 → 排队，关闭后自动弹下一条）。测试：App.test 新增 2 例（空队列点按钮面板出现；
> 关闭哨兵后深链接力、再关闭队列清空），前端 120→122，vue-tsc 零错误。

> 已完成（2026-12-13）：**重新下载后置灰的文件操作按钮不恢复（用户真机反馈，待随 v0.3.15 发版）**。
> 根因：App.vue 的文件存在性探测每会话每任务只探一次，且 `missingFiles` 只加不清——文件被外部删除
> 后即使重新下载成功回到完成态，探测不再运行，打开/所在文件夹/另存为一直置灰。
> 修复：标记 missing 的 id 在任务再次进入完成态时重探（确认存在即移除），watch 改按 id:status
> 对触发；仅“确认存在”视为稳定答案缓存。新增 App 级回归测试 1 例（模拟 missing→重下→恢复）。
> 前端 113→114，vue-tsc 零错误。临时规避：重启应用（探测会重新跑）。

> 已完成（2026-12-13）：**CI 可诊断性 + 救援发布闸门（待随 v0.3.15 发版）**。ci.yml 的测试步骤改为
> `tee cargo-test.log`（`set -o pipefail` 保持失败红灯）；失败时新增两步：解析 libtest 的 `failures:`
> 块把用例名打成 `::error::` 注解（匿名 API 也能读到，不必拉 job log），并把日志作为产物上传（保留 7 天）。
> core：`try_publish_rescue` 在验证窗口（`pending_arm`/`armed`）期间拒绝发布新窗口，消除「5s 验证 vs
> 6s 冷却只剩 0.9s、判定又依赖 300ms 心跳」的竞态，避免慢机器/CI 上漏进第二波无效救援。
> 验证：Rust 77 例全绿（新增 `rescue_publish_gate_budget_and_kill_switch` 单测），前端 113 例不变（随后重新下载置灰修复 +1 → 114）。

> 已完成（2026-12-13）：**v0.3.14 发版**（救援策略升级 + 完成任务重新下载）。流程：
> 版本 4 处升 0.3.14（0332453）→ CRX3 重打且扩展 ID 校验一致 → gh-pages 同步 crx+update.xml
> （b5f2e53）→ tag v0.3.14 推送（main ad15ebe..0332453，2 笔）→ Release CI 约 8 分钟 → 16 资产，
> latest.json = 0.3.14 三平台带签名（更新 URL 走 ghfast.top 镜像）→ **真机 OTA 0.3.13→0.3.14 验证通过**
> （UIA 自动化：点版本号→下载并安装→NSIS 静默安装→自动拉起，界面显示 v0.3.14；脚本存
> `.temp\ota-verify-running.ps1`）。跨盘另存为（copy+delete 降级）仍待用户下次实际使用时观察。

> 已完成（2026-12-13）：**重复 URL 检测（用户需求，已随 v0.3.15 发版）**。新建下载提交时先
> `list_tasks` 按下载地址**精确匹配**历史任务（fail-open：查询失败不拦截添加）：命中则不提交，弹内嵌
> 确认条——展示任务名、当前状态、终态任务探测 `task_file_exists` 的「文件仍存在/已不存在」与输出路径；
> 主按钮按状态自适应：完成→「重新下载」（redownload_task）、暂停/失败→「继续下载」（resume_task）、
> 进行中→「定位到该任务」；另有「仍要新建」（submit(true) 跳过检测）与「取消」。主动作完成后 emit
> `locate`，App 侧 `scrollIntoView` + `.card.flash` 高亮闪烁 1.9s 定位到该任务卡（TaskCard 根节点加
> `data-task-id`）。设计取舍：确认条出现时不立即滚动（模态面板盖着列表无意义），点主按钮后定位。
> 交互细节：`@click="submit"` 会把 PointerEvent 当首个参数传入——submit(force) 必须显式绑定
> `submit()`。测试：前端 107→113（重复检测 6 用例：拦截+存在性/缺失提示/仍要新建/完成态主按钮/
> 暂停态续传/无匹配直加）。Rust 无改动（复用既有命令）。vue-tsc 零错误。

> 已完成（2026-12-13）：**失败可观测性（一期 P0，f571bec + 5907755 + ebaea92，已随 v0.3.15 发版）**。
> core：`TaskStats` 原子计数（retries / rescue_published / rescue_hits / accel_disabled）→ `EngineStats`
> 快照随 `EngineEvent::Progress` 上报；worker 全部重试点与 HLS 分段重试点计入 retries（救援零字节
> 吸收不计，与不耗重试预算语义一致）；`Ok(true)` 的救援窗口才算命中。manager `TaskInfo` 增 4 字段
> （serde default，旧 tasks.json 自动兼容），Progress 映射进快照。前端：任务卡 stats 行诊断片段
> 「重试 N · 救援 H/P · 加速已停」（非零才渲染）+ tooltip 解释；types 4 字段可选；i18n 双语 +6 key；
> lib.rs 失败日志附摘要「（重试 X 次，救援命中 Y/Z，加速判定未达标）」。
> **顺带修复存量缺陷**（f571bec）：ActiveGuard 成对计数只写了减半边，救援连接不进 active_workers，
> 增益验证 workers_now 恒等基线、击杀开关从未触发；旧 hits==3 断言被 512KiB 窗口下限兜底掩盖——
> 由本次增益测试的 accel_disabled 断言暴露（踩坑 #15）。修复后增益测试真实验证停发，全绿。
> 测试：Rust 73→76（manager patch_info 单测、集成 flaky server 重试计数、store 旧快照兼容），
> 前端 102→107（诊断行 5 用例）。vue-tsc 零错误。不发版，合走 v0.3.15。

> 已完成（2026-12-13）：**救援策略升级（一期 P0，6161b39，已随 v0.3.14 发版）**。复盘发现原慢段救援**从未端到端生效**：
> ①`take_rescue` 的 stale 判定使窗口发布后几毫秒即被丢弃；②空闲 worker 在快分块完成时立即退出，慢分块 5s
> 后才发布窗口，无人认领；③逐缓冲 EMA 被 TCP 合包尖峰反复重置慢速判定；④旧集成测试
> `slow_segment_rescue_cuts_wall_time` 空转（probe 连接消耗了节流名额，31s 只是逐字节写开销）。
> 新机制（`engine.rs`）：窗口发布自共享游标、认领时按活游标重定基；`RESCUE_MIN_SPAN=512KiB`、每分片最多
> 3 窗、`RESCUE_REPUBLISH_SECS=6`（刻意比 `ACCEL_VERIFY_SECS=5` 长一拍，让击杀开关能拦住下一波）；
> 增益验证 `rescue_gain_ok`（速度增幅 ≥0.8×连接增幅，否则任务级停发救援）；500ms 窗口化 EMA 取代逐缓冲
> 采样；空闲 worker 250ms 轮询等窗；救援连接零字节失败由 `rescue_mode` 静默并吞不耗重试预算；
> `rescue_active` 并发上限=线程数；进度统计改用分片快照求和（救援重复写入不再虚增进度）。core 引入 `log`
> crate，救援命中/停发写日志（只记文件名，不记 URL）；「重试计数/救援命中」UI 暴露仍待做（失败可观测性项）。
> 新增测试：单测 `rescue_gain_verdict_math`，集成 `rescue_gain_verification_disables_useless_waves`（新增
> RangeSlowServer，验证增益不达标后窗口 hits 封顶）与 `refused_rescue_connections_are_absorbed_not_fatal`
>（拒连吸收不致命）。Rust 测试水位 68→73（实测全量复核全绿），前端 102 不变。

> 已完成（2026-12-13）：**v0.3.13 发版**（下载完成操作 + 状态化右键菜单 + 删除悬浮下拉）。流程：
> 版本 4 处升 0.3.13（ccb964e）→ CRX3 重打且扩展 ID 校验一致 → gh-pages 同步 crx+update.xml
> （d680c0b）→ tag v0.3.13 推送（main 14268c1..ccb964e，9 笔）→ Release 16 资产，latest.json
> = 0.3.13 三平台带签名 → 本机手动 NSIS 安装验证（exe 0.3.13，启动/快照恢复/深链正常）。
> 本次未走应用内 OTA 路径（用户直接装包），OTA 链路 0.3.12 时已验证过；下次发版可复验。
> 跨盘另存为（copy+delete 降级）未在真机抽检——待用户下次实际使用时观察。

> 已完成（2026-12-13）：**下载完成操作（一期 P0）**。完成任务卡新增 打开（默认程序）/ 打开所在文件夹
> （`explorer /select` 定位）/ 另存为（`move_completed_file`：同盘 rename、跨盘 copy+delete、拒绝同名
> 覆盖；成功后同步改写内存 info/opts 并立即 flush `tasks.json`，重启后路径不丢）；任务卡右键弹出
> 状态化菜单（下载中→暂停/取消/连文件删；暂停→继续；失败→重试；完成→三个文件操作+删除项），
> 拦截 WebView 默认右键菜单；删除按钮悬浮 150ms 出下拉「仅删除任务（默认）/删除任务和已下载文件
> （二次确认）」，非完成态保留原两击确认；文件缺失（外部移动/删除）由 `task_file_exists` 探测后
> 三个文件操作置灰。测试 61→68（Rust，manager 移动/拒绝/缺文件 5 例）与 83→102（前端，菜单
> 交互/完成态按钮/IPC 封装 19 例），vue-tsc 零错误。**待与救援策略升级合并走 v0.3.13 发版。**

> 已完成（2026-12-13）：**竞品调研并排入开发计划**。该 GPL-3.0 竞品 25.5k Star /
> 90 万 Release 下载量（不可复制代码，仅借鉴思路）；核心可借鉴三点已排入
> 「后续计划」一~三期：救援策略（动态再切分 + 增益验证 + 空片并吞）、扩展桥（媒体嗅探 +
> 登录态透传 + 回环 WS）、直播录制（托管 N_m3u8DL-RE 而非自研）。明确不做：协议插件化、
> aria2 RPC、TLS 指纹模拟（rquest 全 yanked）。报告存 `G:\TeleAgent-WorkSpace\`（不入库）。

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

1. 先读本文件顶部「一分钟速览 + v0.3.15 发版内容」+ `README.zh-CN.md`（功能/发版章节）；
2. `git log --oneline -10` 与 `git status` 确认最新状态与工作区；
3. 动手前跑 `cargo test --workspace`（86 例）与 `cd apps\desktop && pnpm test`（120 例）确认基线全绿；
4. 遵守「协作与提交规则」一节（方案先行 / 语义分组提交 / 推送与发版先确认）；
   界面偏好图标按钮/紧凑布局/深色主题，文档用中文；
5. 涉及删除、改写历史、轮换密钥、对外发布等敏感操作仍需用户明确确认；
6. 下一版是二期开工（扩展桥/直播录制/增量更新），先与用户定排期；发版严格走 SOP。

> AI生成
