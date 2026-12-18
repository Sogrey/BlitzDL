<div align="center">

# ⚡ BlitzDL

**BlitzDL — 一个用 Rust 编写的快速、免费的多线程下载器。**

跨平台 CLI + 桌面端（Tauri 2）· 多线程分块下载 · 断点续传 · 限速 · 校验 · 代理 · HLS 视频下载（m3u8 → mp4）

[English](README.md) | [简体中文](README.zh-CN.md) | [Wiki](https://github.com/Sogrey/BlitzDL/wiki)

![Made with Rust](https://img.shields.io/badge/Rust-1.75%2B-orange) ![License: MIT](https://img.shields.io/badge/License-MIT-yellow) ![Platform](https://img.shields.io/badge/Platform-Windows%20%7C%20macOS%20%7C%20Linux-green)

</div>

---

BlitzDL 是一个开源下载器，提供**多线程分块下载与断点续传**能力，作为 IDM、TDM Fast 等
商业多线程下载工具的免费替代。纯 Rust 内核，无捆绑运行时，无遥测。

> 开发者接入手册（开发状态 / 发版 SOP / 踩坑清单）：见 [DEV-STATUS.md](DEV-STATUS.md)。
>
> 使用文档（安装 / 快速上手 / 功能详解 / 视频与 HLS / 浏览器扩展 / CLI 手册 / 常见问题 / 架构）：见 [Wiki](https://github.com/Sogrey/BlitzDL/wiki)。

- **CLI** — 可脚本化的单任务 / 批量下载，带进度条
- **桌面端** — Tauri 2 + Vue 3 任务管理，一键暂停 / 继续 / 重试 / 删除

## 功能特性

- ✅ 多线程 HTTP(S) 分块下载（`Range` 请求）
- ✅ 慢段救援：先完成的连接自动接管被限流拖慢分块的尾部（动态检测，逐块仅一次）
- ✅ 断点续传（`.blitzdl.json` 边车文件 + `If-Range` 资源变更检测）
- ✅ HLS 视频下载（m3u8）：master 多码率清单、AES-128 解密、fMP4 init 分片、分片并发、断点续传，ffmpeg 自动转封装为 mp4（无 ffmpeg 时保留可播放的 `.ts`）
- ✅ 视频页自动解析：HTML 嗅探内嵌媒体链接，内置托管 [yt-dlp](https://github.com/yt-dlp/yt-dlp) 兑底（首次使用自动下载，无需手动安装）
- ✅ 任务级与全局限速（共享异步令牌桶，运行期热调）
- ✅ 校验（MD5 / SHA-1 / SHA-256，流式哈希）
- ✅ 代理支持（`http://` / `https://` / `socks5://`，同步作用于 yt-dlp 兑底）
- ✅ 从 URL 列表文件批量下载
- ✅ 无 `Range` 服务器自动单流回退
- ✅ 自定义请求头 / User-Agent
- ✅ ⚡ BitComet/迅雷风格分段视图（CLI `-S`，桌面端任务卡片）
- ✅ 深度链接交付：网页点击即可唤起软件并预填任务（`blitzdl://add?url=…`，安装器自动注册协议）
- ✅ 浏览器扩展（Chrome / Edge MV3）：点下载先问本地应用（`127.0.0.1` 回环），应用没运行就照常由浏览器下载
- ✅ 任务列表跨重启持久化：未完成的任务重启后保持「已暂停」，headers / 代理 / 校验参数一并保留
- ✅ 界面中英双语（vue-i18n）：顶栏一键切换，自动记住选择，首启跟随系统语言
- ✅ 纯 Rust，跨平台（Linux / macOS / Windows），免费且 MIT 协议

## 仓库结构

```
blitzdl/
├── crates/
│   ├── blitzdl-core/   # 下载引擎（分块、续传、限速、校验）
│   └── blitzdl-cli/    # `blitzdl` 命令行工具（clap + indicatif）
└── apps/
    ├── desktop/        # Tauri 2 + Vue 3 桌面端
    │   ├── src/        # 前端
    │   └── src-tauri/  # Rust 命令与事件桥
    └── extension/      # Chrome/Edge MV3 浏览器扩展
```

## 从源码构建

需要 Rust 1.75+（桌面端另需 Node 18+ 与 pnpm）。

```
git clone https://github.com/Sogrey/blitzdl
cd blitzdl

# CLI
cargo build --release -p blitzdl-cli
# 产物: target/release/blitzdl

# 测试（单元 + 集成，内置进程内 HTTP 服务器）
cargo test

# 桌面端（开发模式）
cd apps/desktop
pnpm install
pnpm tauri dev
```

## CLI 用法

```
# 基本下载（默认 8 线程，保存到当前目录）
blitzdl https://example.com/file.zip

# HLS 视频：m3u8 → mp4（有 ffmpeg 自动转封装；无 ffmpeg 保留可播放的 .ts）
blitzdl -o video.mp4 https://example.com/stream/master.m3u8

# 直接粘视频页链接：自动嗅探页面内的媒体链接，嗅探不到时
# 兑底调用内置托管的 yt-dlp（首次使用自动下载）
blitzdl https://www.some-video-site.com/watch/12345

# 指定输出文件或目录
blitzdl -o output.zip https://example.com/file.zip

# 16 个并发连接
blitzdl -t 16 https://example.com/big.iso

# BitComet/迅雷风格分段视图（分段条 + 每线程一行）
blitzdl -S -t 16 https://example.com/big.iso

# 整个运行限速 2 MB/s
blitzdl -L 2MB https://example.com/big.iso

# 下载后校验
blitzdl -c sha256:0f5e1a... https://example.com/file.zip

# 从列表文件批量下载（每行一个 URL，'#' 注释）
blitzdl -b links.txt -o downloads/

# 恢复中断的任务（或直接重跑同一条命令——会自动续传)
blitzdl -r file.zip.blitzdl.json

# 走代理
blitzdl -x http://127.0.0.1:7897 https://example.com/file.zip

# 附加请求头
blitzdl -H "Authorization: Bearer xxx" https://example.com/file.zip
```

任意时刻 **Ctrl+C** 中断下载：进度已保存可恢复。再按一次强制退出。

### 参数

```
-o, --output <PATH>    输出文件（单 URL）或目录
-t, --threads <NUM>    并发连接数 [默认: 8]
-L, --limit <SPEED>    整个运行的限速，如 2MB / 1.5MiB / 512KB
-c, --checksum <SPEC>  校验: sha256:<hex> | md5:<hex> | sha1:<hex>
-x, --proxy <URL>      http:// | https:// | socks5:// 代理
-H, --header <H>       附加请求头 `Name: value`（可重复）
-b, --batch <FILE>     从文件读取 URL 列表
-r, --resume <META>    从 `.blitzdl.json` 恢复任务
-S, --segments         BitComet/迅雷风格分段视图
    --no-resume        强制全新下载
    --no-ytdlp         禁用视频页的 yt-dlp 兑底解析
    --ipv6             偏好 IPv6（默认偏好 IPv4）
    --any-ip           使用系统解析顺序（happy-eyeballs）
-q, --quiet            不显示进度条，只输出结果行
-A, --user-agent <UA>  自定义 User-Agent
    --timeout <SECS>   请求超时 [默认: 60]
-V, --version          输出版本
-h, --help             输出帮助
```

## 浏览器扩展（Chrome / Edge）

仓库自带扩展（`apps/extension`）：网页里点击下载链接，扩展会先通过**本地回环**（`127.0.0.1:39100`）
问一下 BlitzDL——应用在运行就取消浏览器下载并预填新建任务弹窗（是否开始仍由你确认）；**应用没运行，
浏览器下载原样继续**，不会出现「点了取消就什么都没有」的情况。全程没有自定义协议弹窗。

安装（两种方式，按需选一种）：

**方式一：管理员一键安装（Chrome 推荐）** — 在应用顶栏打开「扩展」面板，点「一键安装到浏览器」，
确认一次 UAC 即可。程序会向 `HKLM\SOFTWARE\Policies\Google\Chrome\ExtensionInstallForcelist`
写入强制安装策略（自动复用已有的数字坑位，不覆盖其他软件的条目），**Chrome 重启后自动从公开更新源
拉取并启用扩展**，无需开发者模式，也不受「已卸载/已停用」误操作影响。面板里的「移除浏览器集成」
可一键撤销该策略（同样需要一次 UAC）。

> Edge 限制：微软规定，**未加入 Active Directory 域的 Windows 机器上，强制安装策略只对 Edge 加载项
> 商店里的扩展生效**。因此该方式在非域环境会自动跳过 Edge 并在面板提示改用方式二；只有域机器或扩展
> 上架 Edge 加载项商店后才支持 Edge 强制安装。

**方式二：引导式安装（无需管理员，Chrome / Edge 通用）** — 在「扩展」面板点「引导式安装」，自动打开
浏览器的扩展管理页并把扩展路径复制到剪贴板；然后开启「开发人员模式」、点「加载解压缩的扩展」、
粘贴路径（Ctrl+V）即可。

手动备用方案（开发者模式）：打开 `edge://extensions`，开启「开发人员模式」，点击「加载解压缩的扩展」，选择
BlitzDL 安装目录下的 `extension` 文件夹（面板会显示路径并可一键复制）。每个 GitHub
Release 也附带独立的 `blitzdl-extension-<tag>.zip`。

说明：

- 需已安装桌面端；深度链接 `blitzdl://` 仍在（安装器注册），用于冷启动等场景，但扩展日常交接走本地回环。
- **0.3.2 起签名密钥已轮换，扩展 ID 变为 `dpmihmfoalenmdodnpkapinocedodcpl`**：如果你之前手动加载过 0.3.1 的扩展，请先在扩展管理页移除旧条目，再按上面方式装新包（旧扩展不会自动消失）。
- 扩展弹窗有总开关，并展示最近接管的链接（含「已交给 BlitzDL」「BlitzDL 未运行，浏览器下载」「Alt 旁路」等结果）。
- **Alt 旁路默认关闭**：在扩展弹窗勾选「按住 Alt 点击链接时走浏览器下载」后，需要授权一次「读取网页」权限——
  浏览器后台读不到键盘状态，只能靠注入一个极小的脚本记录按 Alt 的那一下。授权只用于这一点，不采集页面内容。
- 非 http(s) 链接一律不拦截；应用与扩展都要 ≥ 0.3.19 才具备回环交接（旧扩展仍走协议弹窗）。

## 工作原理

1. **探测** — 以 `Range: bytes=0-0` 发起 `GET`，获知总大小、服务器是否支持
   Range、`ETag`/`Last-Modified` 校验器以及 `Content-Disposition` 中的文件名。
2. **规划** — 将文件切分为多个分块（不小于 1 MiB），预分配输出文件并立刻
   持久化 `.blitzdl.json` 边车。
3. **工作线程** — 每个分块一条连接（HTTP/1.1，每流独立拥塞窗口），各自 seek
   到自己的偏移写入，共享同一个限速桶。中断的分块按指数退避重试。
   `If-Range` 确保续传不会混入已变更的远端数据：检测到变更则整体重下。
4. **收尾** — 同步落盘、可选校验、清理边车文件。

对于 `m3u8` 链接，任务改走专用 HLS 管线：master 清单选最高码率变体；分片并发下载（处理
AES-128 解密与 fMP4 init 分片），暂存到兼作断点状态的 `<输出>.parts/` 目录，最后拼接，
输出名为 `*.mp4` 时调用 `ffmpeg -c copy` 转封装。直播流（无 `#EXT-X-ENDLIST`）
不支持，仅支持点播（VOD）。

## 路线图

- [x] Range 分块下载
- [x] 断点续传（含 `If-Range` 资源变更检测）
- [x] 进度条（CLI 与桌面端）
- [x] ⚡ 分段视图：BitComet/迅雷风格分段条 + 线程明细（CLI `-S`，桌面端任务卡片）
- [x] 限速（任务级 + 全局，热调）
- [x] 校验（MD5 / SHA-1 / SHA-256）
- [x] 代理支持
- [x] 批量下载
- [x] HLS 视频下载（m3u8 → mp4，AES-128、fMP4、断点续传）
- [x] 视频页自动解析（HTML 嗅探 + 内置 yt-dlp 兑底）
- [x] 多平台 CI/CD（tag `v*` → GitHub Release：CLI 多平台二进制 + 桌面端安装包）
- [x] 深度链接 `blitzdl://add?url=…`：唤起软件并自动预填新建任务（等用户确认后开始；安装器自动注册/注销协议）
- [x] 浏览器扩展（Chrome/Edge）：先经本地回环问应用，接了才取消浏览器下载；协议弹窗已移除（深度链接保留为冷启动备路）
- [x] 扩展安装两种方式：管理员一键安装（Chrome 策略强制装；Edge 非域受官方限制）+ 引导式安装
- [x] 应用内自动更新（minisign 签名校验，无需 OV/EV 证书）
- [ ] 扩展上架 Edge 加载项商店（上架后 Edge 一键安装完整可用）
- [ ] 直播流录制（无 `ENDLIST` 的 HLS）
- [x] 桌面端重启后的任务列表持久化（快照原子写入，保留最近 200 条，退出时落盘）
- [ ] 种子 / Metalink（借助外部工具）

下期任务：

- [x] 日志接入：`tauri-plugin-log` 按日分文件（`blitzdl-YYYY-MM-DD.log`，OS 日志目录，仅关键事件，保留最近 14 天），状态栏「日志」按钮打开目录；CLI 侧已有日志
- [x] 前端单元测试（Vitest，113 例：format/types 工具函数、useTasks 事件 store、useUpdater 状态机、任务卡片与新建面板交互、i18n 语言目录与切换、App 级语言切换；已接入 CI）
- [x] 界面国际化 i18n（vue-i18n：zh-CN / en-US，顶栏一键切换，选择持久化到 localStorage，首启跟随系统语言；Rust 日志保持中文）

## 自动更新

顶栏产品名旁显示当前版本号，点击即检查更新，有新版本时会在下方出现「下载并安装」。
启动时也会自动静默检查一次：只在确实有新版本时才弹提示条，已是最新或离线时完全不打扰。

- 更新包用 **minisign 密钥**签名，应用内置公钥验签通过后才安装——与 Windows 代码签名证书无关，
  因此**没有 OV/EV 证书也能正常更新**。
- 首次安装与后续更新是两件事：首次安装的 SmartScreen 提示来自未做 Authenticode 签名的安装包；
  自动更新只是把已验签的新安装包交给系统安装器，不会因此被拦。
- 桌面端自动更新覆盖 Windows 与 macOS（Apple Silicon）。macOS Intel 桌面安装包自 0.3.2 起不再构建
  （GitHub 已下线 Intel macOS runner），Intel Mac 用户请使用 CLI 版本。
- 更新检查与安装包下载直接走 GitHub Release，**不预置第三方镜像**：这类免费加速域名生死无常，
  而镜像一旦写进 `latest.json`，就等于让所有已安装版本的 OTA 一起失效。需要镜像时可在发版时用
  `BLITZDL_UPDATE_URL_BASE` 显式指定；下载失败时横幅提供「重试」与「手动下载」两条出路。

## 发布

推送 tag 即发布：

```
git tag v0.1.0
git push origin v0.1.0
```

[Release 工作流](.github/workflows/release.yml) 会在三大平台构建（CLI：Linux
x86_64 glibc/musl、Windows x64、macOS x64/ARM64；桌面端：NSIS `.exe`、
`.deb`/`.AppImage`、`.dmg`/`.app.tar.gz`——macOS 桌面安装包**仅 Apple Silicon**），
并发布附 `SHA256SUMS.txt` 与 `latest.json`
（自动更新清单）的 GitHub Release。预发布 tag（如 `v0.2.0-rc1`）会自动标记为 pre-release。

### 发版所需的仓库 Secret

桌面端更新包必须签名，CI 缺少任一 Secret 时 desktop 构建会失败：

| Secret | 内容 |
| --- | --- |
| `TAURI_SIGNING_PRIVATE_KEY` | `tauri signer generate` 产出的私钥文件**全文** |
| `TAURI_SIGNING_PRIVATE_KEY_PASSWORD` | 该私钥的密码 |

私钥丢失后无法再发布可用更新（老版本客户端会验签失败），请离线另存备份。
本地出包时把 `TAURI_SIGNING_PRIVATE_KEY` 设为私钥文件路径即可。

## 同类项目

- [Para-DL](https://github.com/tawsifx/Para-DL) — 16 通道 Rust CLI，带反限速看门狗
  （本项目功能范围的灵感来源）。
- aria2 / Motrix — 成熟的开源替代。

## 许可证

MIT © [Sogrey](https://github.com/Sogrey)

> AI生成
