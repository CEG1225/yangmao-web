use chrono::{DateTime, NaiveDate, NaiveDateTime, TimeZone, Utc};
use serde_json::{json, Value};

#[derive(Debug, Clone)]
pub struct RawItem {
    pub title: String,
    pub url: String,
    pub summary: String,
    pub published_at: i64,
    pub source: &'static str,
    pub source_name: &'static str,
    pub extra: Option<Value>,
}

pub const UA: &str = "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0 Safari/537.36";

pub const SOURCES: &[(&str, &str)] = &[
    ("linuxdo", "LINUX DO 福利羊毛"),
    ("xianbao", "线报酷"),
    ("nodeseek", "NodeSeek"),
    ("v2ex", "V2EX"),
    ("appinn", "小众软件"),
    ("gamerpower", "GamerPower 免费游戏"),
];

pub type SourceResult = (&'static str, &'static str, Result<Vec<RawItem>, String>);

pub async fn fetch_all(client: &reqwest::Client) -> Vec<SourceResult> {
    let mut set = tokio::task::JoinSet::new();
    for &(key, name) in SOURCES {
        let c = client.clone();
        set.spawn(async move {
            let r = fetch_source(&c, key).await;
            (key, name, r)
        });
    }
    let mut out = Vec::new();
    while let Some(res) = set.join_next().await {
        match res {
            Ok(v) => out.push(v),
            Err(e) => out.push(("unknown", "unknown", Err(format!("task join error: {e}")))),
        }
    }
    // stable order
    out.sort_by_key(|(k, _, _)| SOURCES.iter().position(|(s, _)| s == k).unwrap_or(99));
    out
}

pub async fn fetch_source(client: &reqwest::Client, key: &'static str) -> Result<Vec<RawItem>, String> {
    match key {
        "linuxdo" => fetch_linuxdo(client).await,
        "xianbao" => fetch_xianbao(client).await,
        "nodeseek" => fetch_nodeseek(client).await,
        "v2ex" => fetch_v2ex(client).await,
        "appinn" => fetch_appinn(client).await,
        "gamerpower" => fetch_gamerpower(client).await,
        _ => Err(format!("unknown source {key}")),
    }
}

async fn get_text(client: &reqwest::Client, url: &str) -> Result<String, String> {
    let resp = client
        .get(url)
        .header(reqwest::header::USER_AGENT, UA)
        .header(reqwest::header::ACCEPT, "application/rss+xml, application/atom+xml, application/json, text/xml, */*")
        .timeout(std::time::Duration::from_secs(25))
        .send()
        .await
        .map_err(|e| format!("请求失败: {e}"))?;
    let status = resp.status();
    let text = resp.text().await.map_err(|e| format!("读取响应失败: {e}"))?;
    if !status.is_success() {
        return Err(format!("HTTP {status}"));
    }
    Ok(text)
}

// ---------- 各来源 ----------

async fn fetch_linuxdo(client: &reqwest::Client) -> Result<Vec<RawItem>, String> {
    let xml = get_text(client, "https://linux.do/c/welfare/36.rss").await?;
    let now = Utc::now().timestamp();
    let mut out = Vec::new();
    for b in blocks(&xml, "item") {
        let title = field(b, &["title"]).unwrap_or_default();
        let link = field(b, &["link"]).unwrap_or_default();
        let desc = field(b, &["description"]).unwrap_or_default();
        let author = field(b, &["dc:creator"]).unwrap_or_default();
        let published_at = field(b, &["pubDate"]).and_then(|d| parse_date(&d)).unwrap_or(now);
        if title.is_empty() || link.is_empty() {
            continue;
        }
        out.push(RawItem {
            title,
            url: link,
            summary: truncate_chars(&desc, 260),
            published_at,
            source: "linuxdo",
            source_name: "LINUX DO 福利羊毛",
            extra: if author.is_empty() { None } else { Some(json!({"author": author})) },
        });
    }
    Ok(out)
}

/// 线报酷开放 API 的公开分类流（别名, 板块名, 是否按「现金/羊毛关键词」过滤）
const XB_BOARDS: &[(&str, &str, bool)] = &[
    ("weibo", "微博线报", false),
    ("haodan", "好单线报", false),
    ("kanong", "卡农社区", true),
    ("zuankeba", "赚客吧", true),
    ("xinzuanba", "新赚吧", true),
    ("xiaodigu", "小嘀咕", true),
    ("mianfei", "免费赚钱中心", true),
    ("iqnew", "爱Q生活网", true),
    ("xiaodao", "小刀娱乐网", true),
    ("huluxia", "葫芦侠三楼", true),
];

async fn fetch_xianbao(client: &reqwest::Client) -> Result<Vec<RawItem>, String> {
    let now = Utc::now().timestamp();
    let mut out = Vec::new();
    let mut last_err: Option<String> = None;

    for &(alias, board, cash_board) in XB_BOARDS {
        let url = format!("https://new.xianbao.fun/api/v1/feed?cate={alias}&limit=20");
        let body = match get_text(client, &url).await {
            Ok(b) => b,
            Err(e) => {
                last_err = Some(format!("{board}: {e}"));
                continue;
            }
        };
        let v: Value = match serde_json::from_str(&body) {
            Ok(v) => v,
            Err(e) => {
                last_err = Some(format!("{board}: JSON 解析失败 {e}"));
                continue;
            }
        };
        let items = v["data"]["items"].as_array().cloned().unwrap_or_default();
        for it in items {
            let title = it["title"].as_str().unwrap_or("").trim().to_string();
            let link = it["url"].as_str().unwrap_or("").trim().to_string();
            if title.is_empty() || link.is_empty() {
                continue;
            }
            let content = it["content"].as_str().unwrap_or("").trim().to_string();
            let text = format!("{title} {content}");
            // 现金类板块（卡农/赚客吧/新赚吧/小嘀咕）聊天帖多，只保留命中羊毛关键词的
            if cash_board && !is_cash_worthy(&text) {
                continue;
            }
            // 提问帖 / 无效帖跳过
            let tt = title.trim();
            if tt.ends_with('?') || tt.ends_with('？') || tt.contains("怎么") {
                continue;
            }
            let published_at = it["published_at"].as_i64().filter(|v| *v > 0).unwrap_or(now);
            let price = it["price"].clone();
            let author = it["author"].as_str().unwrap_or("").to_string();
            let sub = it["category"]["name"].as_str().unwrap_or("").to_string();
            let extra = json!({ "board": board, "sub": sub, "price": price, "author": author });
            let summary = if content == title { String::new() } else { truncate_chars(&content, 200) };
            out.push(RawItem {
                title,
                url: link,
                summary,
                published_at,
                source: "xianbao",
                source_name: "线报酷",
                extra: Some(extra),
            });
        }
    }

    if out.is_empty() {
        if let Some(e) = last_err {
            return Err(e);
        }
    }
    Ok(out)
}

async fn fetch_nodeseek(client: &reqwest::Client) -> Result<Vec<RawItem>, String> {
    let xml = get_text(client, "https://rss.nodeseek.com/").await?;
    let now = Utc::now().timestamp();
    let mut out = Vec::new();
    for b in blocks(&xml, "item") {
        let title = field(b, &["title"]).unwrap_or_default();
        let link = field(b, &["link"]).unwrap_or_default();
        let desc = field(b, &["description"]).unwrap_or_default();
        let cat = field(b, &["category"]).unwrap_or_default();
        let published_at = field(b, &["pubDate"]).and_then(|d| parse_date(&d)).unwrap_or(now);
        if title.is_empty() || link.is_empty() {
            continue;
        }
        if cat.to_lowercase().contains("trade") {
            continue; // 交易贴
        }
        let text = format!("{title} {desc}");
        if !is_deal(&text) {
            continue;
        }
        out.push(RawItem {
            title,
            url: link,
            summary: truncate_chars(&desc, 200),
            published_at,
            source: "nodeseek",
            source_name: "NodeSeek",
            extra: if cat.is_empty() { None } else { Some(json!({"node": cat})) },
        });
    }
    Ok(out)
}

async fn fetch_v2ex(client: &reqwest::Client) -> Result<Vec<RawItem>, String> {
    let xml = get_text(client, "https://www.v2ex.com/index.xml").await?;
    let now = Utc::now().timestamp();
    let mut out = Vec::new();
    for b in blocks(&xml, "entry") {
        let title = field(b, &["title"]).unwrap_or_default();
        let link = attr(b, "link", "href").unwrap_or_default();
        let content = field(b, &["content"]).or_else(|| field(b, &["summary"])).unwrap_or_default();
        let published_at = field(b, &["published"])
            .or_else(|| field(b, &["updated"]))
            .and_then(|d| parse_date(&d))
            .unwrap_or(now);
        if title.is_empty() || link.is_empty() {
            continue;
        }
        if ["[酷工作]", "[求职]", "[二手]", "[交易]"].iter().any(|p| title.starts_with(p)) {
            continue;
        }
        let text = format!("{title} {content}");
        if !is_deal(&text) {
            continue;
        }
        out.push(RawItem {
            title,
            url: link,
            summary: truncate_chars(&content, 220),
            published_at,
            source: "v2ex",
            source_name: "V2EX",
            extra: None,
        });
    }
    Ok(out)
}

async fn fetch_appinn(client: &reqwest::Client) -> Result<Vec<RawItem>, String> {
    let xml = get_text(client, "https://www.appinn.com/feed/").await?;
    let now = Utc::now().timestamp();
    let mut out = Vec::new();
    for b in blocks(&xml, "item") {
        let title = field(b, &["title"]).unwrap_or_default();
        let link = field(b, &["link"]).unwrap_or_default();
        let desc = field(b, &["description"]).unwrap_or_default();
        let published_at = field(b, &["pubDate"]).and_then(|d| parse_date(&d)).unwrap_or(now);
        if title.is_empty() || link.is_empty() {
            continue;
        }
        let text = format!("{title} {desc}");
        if !is_deal(&text) {
            continue;
        }
        out.push(RawItem {
            title,
            url: link,
            summary: truncate_chars(&desc, 220),
            published_at,
            source: "appinn",
            source_name: "小众软件",
            extra: None,
        });
    }
    Ok(out)
}

async fn fetch_gamerpower(client: &reqwest::Client) -> Result<Vec<RawItem>, String> {
    let body = get_text(client, "https://www.gamerpower.com/api/giveaways?platform=pc").await?;
    let v: Value = serde_json::from_str(&body).map_err(|e| format!("JSON 解析失败: {e}"))?;
    let arr = v.as_array().cloned().unwrap_or_default();
    let now = Utc::now().timestamp();
    let mut out = Vec::new();
    for it in arr {
        let title = it["title"].as_str().unwrap_or("").trim().to_string();
        let url = it["open_giveaway_url"].as_str().unwrap_or("").trim().to_string();
        if title.is_empty() || url.is_empty() {
            continue;
        }
        let worth = it["worth"].as_str().unwrap_or("").to_string();
        let end_date = it["end_date"].as_str().unwrap_or("").to_string();
        let platforms = it["platforms"].as_str().unwrap_or("").to_string();
        let kind = it["type"].as_str().unwrap_or("").to_string();
        let desc = it["description"].as_str().unwrap_or("").to_string();
        let published_at = it["published_date"].as_str().and_then(parse_date).unwrap_or(now);
        if now - published_at > 30 * 86400 {
            continue; // 只保留近 30 天的活动
        }
        let mut summary = String::new();
        if !worth.is_empty() && worth != "N/A" {
            summary.push_str(&format!("价值 {worth}"));
        }
        if !end_date.is_empty() && end_date != "N/A" {
            if !summary.is_empty() {
                summary.push_str(" · ");
            }
            summary.push_str(&format!("截止 {end_date}"));
        }
        let d = strip_tags(&desc);
        if !d.is_empty() {
            if !summary.is_empty() {
                summary.push_str(" · ");
            }
            summary.push_str(&truncate_chars(&d, 120));
        }
        out.push(RawItem {
            title,
            url,
            summary,
            published_at,
            source: "gamerpower",
            source_name: "GamerPower 免费游戏",
            extra: Some(json!({
                "worth": worth, "end_date": end_date, "platforms": platforms,
                "type": kind, "thumbnail": it["thumbnail"].as_str().unwrap_or("")
            })),
        });
    }
    out.sort_by(|a, b| b.published_at.cmp(&a.published_at));
    Ok(out)
}

// ---------- 关键词过滤 ----------

const DEAL_KW: &[&str] = &[
    "免费", "白嫖", "羊毛", "限免", "折扣", "优惠", "特惠", "立减", "返现", "返利", "抽奖", "赠送",
    "领取", "0元", "零元", "试用", "福利", "半价", "低至", "特价", "便宜", "秒杀", "补贴", "红包",
    "兑换码", "促销", "首月", "免单", "大促", "买一送一", "限时", "活动", "送 ", "券", "额度",
    "提现", "话费", "流量", "立减金", "体验金", "数币", "数字人民币", "还款", "开户", "金币",
];

pub fn is_deal(text: &str) -> bool {
    let t = text.to_lowercase();
    DEAL_KW.iter().any(|k| t.contains(k))
}

/// 现金类板块（卡农/赚客吧/新赚吧/小嘀咕）的过滤：命中现金/羊毛词且不是「没毛/结束/拉闸」类无效帖
pub fn is_cash_worthy(text: &str) -> bool {
    let t = text.to_lowercase();
    const NEG: &[&str] = &["没毛", "没活动", "结束了", "拉闸", "凉了", "黄了", "抢光", "跑路", "退群"];
    if NEG.iter().any(|k| t.contains(k)) {
        return false;
    }
    const KW: &[&str] = &[
        "立减", "红包", "话费", "流量", "提现", "返现", "返利", "现金", "券", "免费", "领取",
        "抽", "活动", "银行", "信用卡", "数币", "数字人民币", "还款", "权益", "羊毛", "福利",
        "补贴", "优惠", "折扣", "1元", "0元", "5折", "送", "毛", "立返", "秒到", "到账", "积分",
    ];
    KW.iter().any(|k| t.contains(k))
}

// ---------- XML 工具 ----------

/// 取所有 `<tag ...>...</tag>` 内部的切片
pub fn blocks<'a>(xml: &'a str, tag: &str) -> Vec<&'a str> {
    let open = format!("<{tag}");
    let close = format!("</{tag}>");
    let bytes = xml.as_bytes();
    let mut out = Vec::new();
    let mut pos = 0usize;
    while pos < xml.len() {
        let s = match xml[pos..].find(&open) {
            Some(i) => pos + i,
            None => break,
        };
        let after = s + open.len();
        let boundary_ok = match xml[after..].chars().next() {
            Some(c) => c == '>' || c.is_whitespace() || c == '/',
            None => false,
        };
        if !boundary_ok {
            pos = after;
            continue;
        }
        let gt = match xml[after..].find('>') {
            Some(i) => after + i,
            None => break,
        };
        if gt > 0 && bytes[gt - 1] == b'/' {
            pos = gt + 1;
            continue;
        }
        let body_start = gt + 1;
        let end = match xml[body_start..].find(&close) {
            Some(i) => body_start + i,
            None => break,
        };
        out.push(&xml[body_start..end]);
        pos = end + close.len();
    }
    out
}

/// 取第一个 `<tag>...</tag>` 的纯文本内容
pub fn field(block: &str, tags: &[&str]) -> Option<String> {
    for tag in tags {
        let open = format!("<{tag}");
        let close = format!("</{tag}>");
        let s = match block.find(&open) {
            Some(i) => i,
            None => continue,
        };
        let after = s + open.len();
        let boundary_ok = match block[after..].chars().next() {
            Some(c) => c == '>' || c.is_whitespace() || c == '/',
            None => false,
        };
        if !boundary_ok {
            continue;
        }
        let gt = match block[after..].find('>') {
            Some(i) => after + i,
            None => continue,
        };
        let end = match block[gt + 1..].find(&close) {
            Some(i) => gt + 1 + i,
            None => continue,
        };
        let raw = &block[gt + 1..end];
        let v = clean_text(raw);
        if !v.is_empty() {
            return Some(v);
        }
    }
    None
}

/// 取 `<tag ... attr="value">` 的属性值
pub fn attr(block: &str, tag: &str, attr: &str) -> Option<String> {
    let open = format!("<{tag}");
    let s = block.find(&open)?;
    let after = s + open.len();
    let gt = block[after..].find('>')? + after;
    let el = &block[after..gt];
    let needle = format!("{attr}=\"");
    let p = el.find(&needle)? + needle.len();
    let end = el[p..].find('"')? + p;
    let v = el[p..end].trim().to_string();
    if v.is_empty() { None } else { Some(v) }
}

pub fn strip_cdata(s: &str) -> String {
    s.replace("<![CDATA[", "").replace("]]>", "")
}

pub fn strip_tags(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut inside = false;
    for ch in s.chars() {
        match ch {
            '<' => inside = true,
            '>' => inside = false,
            _ if !inside => out.push(ch),
            _ => {}
        }
    }
    decode_entities(&out)
}

pub fn decode_entities(s: &str) -> String {
    let s = s
        .replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&apos;", "'")
        .replace("&nbsp;", " ");
    // 数字实体 &#123; / &#x1f600;
    let mut out = String::with_capacity(s.len());
    let chars: Vec<char> = s.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '&' && i + 2 < chars.len() && chars[i + 1] == '#' {
            let mut j = i + 2;
            let hex = chars[j] == 'x' || chars[j] == 'X';
            if hex {
                j += 1;
            }
            let start = j;
            while j < chars.len() && (if hex { chars[j].is_ascii_hexdigit() } else { chars[j].is_ascii_digit() }) {
                j += 1;
            }
            if j < chars.len() && chars[j] == ';' && j > start {
                let num: String = chars[start..j].iter().collect();
                if let Ok(cp) = u32::from_str_radix(&num, if hex { 16 } else { 10 }) {
                    if let Some(c) = char::from_u32(cp) {
                        out.push(c);
                        i = j + 1;
                        continue;
                    }
                }
            }
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

pub fn clean_text(s: &str) -> String {
    let no_cdata = strip_cdata(s);
    let text = strip_tags(&no_cdata);
    collapse_ws(&text)
}

pub fn collapse_ws(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut last_ws = false;
    for ch in s.chars() {
        if ch.is_whitespace() {
            if !last_ws && !out.is_empty() {
                out.push(' ');
            }
            last_ws = true;
        } else {
            out.push(ch);
            last_ws = false;
        }
    }
    out.trim().to_string()
}

pub fn truncate_chars(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else {
        let mut t: String = s.chars().take(max).collect();
        t.push('…');
        t
    }
}

pub fn parse_date(s: &str) -> Option<i64> {
    let s = s.trim();
    if let Ok(d) = DateTime::parse_from_rfc2822(s) {
        return Some(d.timestamp());
    }
    if let Ok(d) = DateTime::parse_from_rfc3339(s) {
        return Some(d.timestamp());
    }
    for fmt in ["%Y-%m-%d %H:%M:%S", "%Y-%m-%dT%H:%M:%S", "%Y-%m-%d %H:%M"] {
        if let Ok(nd) = NaiveDateTime::parse_from_str(s, fmt) {
            return Some(Utc.from_utc_datetime(&nd).timestamp());
        }
    }
    if let Ok(d) = NaiveDate::parse_from_str(s, "%Y-%m-%d") {
        if let Some(nd) = d.and_hms_opt(0, 0, 0) {
            return Some(Utc.from_utc_datetime(&nd).timestamp());
        }
    }
    None
}
