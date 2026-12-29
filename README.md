# 全网羊毛情报监控 · ym.151379.xyz

一个自托管的「全网羊毛 / 线报 / 免费额度」情报聚合站：后端每 6 小时自动抓取公开信息源，去重、分类、打分，前端以「最新 / 价值排行 / 分类 / 来源」多维度展示。

- 在线地址：<https://ym.151379.xyz>
- 技术栈：Rust（axum + rusqlite + reqwest）+ 原生 HTML/CSS/JS（无构建步骤）
- 数据存储：单文件 SQLite（`data/yangmao.db`）

## 功能

- **6 个公开信息源**，并发抓取，单源失败不影响其它源：
  | key | 名称 | 抓取地址 |
  | --- | --- | --- |
  | `linuxdo` | LINUX DO 福利羊毛 | `https://linux.do/c/welfare/36.rss` |
  | `xianbao` | 线报酷（10 个板块） | `https://new.xianbao.fun/api/v1/feed?cate=<board>` |
  | `nodeseek` | NodeSeek | `https://rss.nodeseek.com/` |
  | `v2ex` | V2EX | `https://www.v2ex.com/index.xml` |
  | `appinn` | 小众软件 | `https://www.appinn.com/feed/` |
  | `gamerpower` | GamerPower 免费游戏 | `https://www.gamerpower.com/api/giveaways?platform=pc` |
- **线报酷板块**（走它的公开只读 API，免密钥）：
  | 板块 | 说明 | 过滤 |
  | --- | --- | --- |
  | 微博线报 / 好单线报 | 商品好价爆料（带价格） | 全收，归「购物 / 实物」 |
  | 卡农社区 / 赚客吧 / 新赚吧 / 小嘀咕 | 信用卡、立减金、红包、话费 | 只保留命中现金/羊毛词的 |
  | 免费赚钱中心 / 爱Q生活网 / 小刀娱乐网 / 葫芦侠三楼 | 现金任务、签到赚钱、话费活动 | 只保留命中现金/羊毛词的 |
- **关键词过滤**：NodeSeek / V2EX / 小众软件只保留命中优惠词（免费、限免、立减、返现、抽奖、券、额度…）的条目；V2EX 跳过酷工作/求职/二手/交易；线报酷跳过提问帖、跳过「没毛/结束/拉闸」类无效帖；GamerPower 只取近 30 天活动。
- **自动分类（12 类）**：`现金 / 红包`、`AI / 大模型`、`云服务 / VPS`、`银行 / 支付`、`话费 / 流量`、`外卖 / 出行`、`Crypto / 空投`、`游戏 / 限免`、`会员 / 影音`、`软件 / 工具`、`购物 / 实物`、`综合福利`。商品板块按标题判定，避免「券后价」把商品错分到现金。
- **价值分（0–100）**：按「免费/白嫖」「限免」「领取/赠送」「折扣」「返现」「现金/红包加成」「话费」「银行活动」「金额大小」「来源权重」「新鲜度」加权计算，高分优先展示。
- **去重**：`sha256(source|url)` 作为主键，同一活动重复抓到只更新不重复入库。
- **自动刷新**：内置调度器每 6 小时一轮（`REFRESH_HOURS` 可改），页面右上角也能手动「立即刷新」；60 天前的旧数据自动清理。
- **前端**：分类页签、搜索（标题/摘要）、来源筛选、时间范围、最新/价值排行排序、板块/价格标签、分页加载、移动端适配。

## API

| 方法 | 路径 | 说明 |
| --- | --- | --- |
| GET | `/api/meta` | 统计、分类计数、各来源状态、上次/下次刷新时间 |
| GET | `/api/deals` | 列表，支持 `cat`、`source`、`q`、`hours`、`sort=latest\|score\|old`、`limit`、`offset` |
| POST | `/api/refresh` | 触发一轮立即刷新（并发保护，同一时间只跑一轮） |
| GET | `/healthz` | 健康检查，返回 `ok` |

## 本地运行

```bash
cargo build --release
./target/release/yangmao-web            # 默认监听 0.0.0.0:8097，数据库 data/yangmao.db
```

环境变量：

| 变量 | 默认值 | 说明 |
| --- | --- | --- |
| `BIND_ADDR` | `0.0.0.0:8097` | 监听地址 |
| `DB_PATH` | `data/yangmao.db` | SQLite 路径 |
| `REFRESH_HOURS` | `6` | 自动抓取周期（小时） |
| `RECLASSIFY` | 未设置 | 设为 `1` 时按当前规则重算全部分类与分数后退出（改完分类词表后用） |

## 部署（本机实际用法）

```bash
# 1. systemd 常驻
systemctl enable --now yangmao-web        # unit: /etc/systemd/system/yangmao-web.service

# 2. Cloudflare Tunnel 暴露到 ym.151379.xyz（cloudflared 常驻）
systemctl enable --now cloudflared-ym     # token 方式，ingress: ym.151379.xyz -> http://127.0.0.1:8097
```

- DNS：`ym.151379.xyz` 为 CNAME → `<tunnel-id>.cfargotunnel.com`（Cloudflare 代理，橙云）。
- 日志：`journalctl -u yangmao-web -f`、`journalctl -u cloudflared-ym -f`。

## 说明

- 只聚合公开页面的标题 / 摘要并链接回原帖，不镜像正文，不绕过登录或风控。
- 优惠信息时效性强，且可能存在地区/身份限制或随时失效，参与前请以官方页面为准。
