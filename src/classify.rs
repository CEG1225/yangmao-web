pub const CATEGORIES: &[(&str, &str)] = &[
    ("ai", "AI / 大模型"),
    ("cloud", "云服务 / VPS"),
    ("bank", "银行卡 / 支付"),
    ("game", "游戏 / 限免"),
    ("member", "会员 / 影音"),
    ("software", "软件 / 工具"),
    ("shopping", "购物 / 实物"),
    ("other", "综合福利"),
];

pub fn cat_name(key: &str) -> &'static str {
    CATEGORIES
        .iter()
        .find(|(k, _)| *k == key)
        .map(|(_, n)| *n)
        .unwrap_or("综合福利")
}

const TABLE: &[(&str, &[&str])] = &[
    (
        "ai",
        &[
            "gpt", "chatgpt", "claude", "gemini", "openai", "deepseek", "大模型", "模型", "api", "token",
            "额度", "kimi", "qwen", "通义", "豆包", "grok", "cursor", "copilot", "midjourney", "suno",
            "openrouter", "ai ", "ai工具", "智能体", "agent",
        ],
    ),
    (
        "cloud",
        &[
            "vps", "云服务器", "服务器", "域名", "主机", "阿里云", "腾讯云", "华为云", "aws", "oracle",
            "甲骨文", "cloudflare", "对象存储", "oss", "cdn", "docker", "托管", "github", "cloud",
            "cloudflare", "azure", "gcp", "nat", "鸡场", "小鸡",
        ],
    ),
    (
        "bank",
        &[
            "银行", "信用卡", "借记卡", "储蓄卡", "开卡", "返现", "u卡", "虚拟卡", "paypal", "wise",
            "汇款", "汇率", "支付", "wallet", "revolut", "n26", "银行卡", "提现",
        ],
    ),
    (
        "game",
        &["游戏", "steam", "epic", "gamer", "手游", "xbox", "psn", "switch", "cdk", "原神", "礼包码", "playstation"],
    ),
    (
        "member",
        &[
            "会员", "vip", "音乐", "视频", "爱奇艺", "优酷", "腾讯视频", "bilibili", "哔哩", "网易云",
            "喜马拉雅", "流量", "话费", "宽带", "netflix", "spotify", "youtube", "wps", "office",
            "网盘", "夸克", "百度网盘", "迅雷", "影视", "音乐会员",
        ],
    ),
    (
        "software",
        &[
            "软件", "app", "工具", "破解", "插件", "开源", "正版", "macos", "windows", "安卓", "ios",
            "限时免费", "桌面端", "客户端", "会员功能", "激活码",
        ],
    ),
    (
        "shopping",
        &[
            "京东", "淘宝", "拼多多", "天猫", "优惠券", "立减", "0元购", "包邮", "试用", "抽奖", "好价",
            "秒杀", "满减", "红包", "商品", "券", "返现券", "领券", "超市", "外卖",
        ],
    ),
];

fn hits(text: &str, kws: &[&str]) -> i64 {
    kws.iter().map(|k| text.matches(k).count() as i64).sum()
}

pub fn classify(title: &str, summary: &str) -> &'static str {
    let text = format!("{} {}", title, summary).to_lowercase();
    let mut best = ("other", 0i64);
    for (key, kws) in TABLE {
        let n = hits(&text, kws);
        if n > best.1 {
            best = (key, n);
        }
    }
    best.0
}

fn any(text: &str, kws: &[&str]) -> bool {
    kws.iter().any(|k| text.contains(k))
}

pub fn score(title: &str, summary: &str, source: &str, published_at: i64, now: i64) -> i64 {
    let text = format!("{} {}", title, summary).to_lowercase();
    let mut s: i64 = 40;

    if any(&text, &["免费", "白嫖", "0元", "零元", "免单", "不花钱", "free", "0 元"]) {
        s += 18;
    }
    if any(&text, &["限免", "限时免费", "免费领", "免费领取", "白嫖"]) {
        s += 12;
    }
    if any(&text, &["领取", "赠送", "白送", "送 ", "送wps", "送会员", "领会员", "领现金"]) {
        s += 8;
    }
    if any(&text, &["抽奖", "抽奖送", "开奖"]) {
        s += 5;
    }
    if any(&text, &["优惠", "折扣", "特价", "立减", "满减", "半价", "低至", "秒杀", "活动", "便宜", "券", "5折", "折起", "大促"]) {
        s += 8;
    }
    if any(&text, &["返现", "返利", "回馈", "奖励"]) {
        s += 8;
    }
    if any(&text, &["试用", "体验"]) {
        s += 4;
    }
    if any(&text, &["额度", "credit", "余额", "礼品", "gift", "礼包", "coup"]) {
        s += 8;
    }

    // 金额加成
    let mut max_value = 0f64;
    for suf in ["元", "刀", "美元", "usd", "$", "€", "块"] {
        for part in text.split(suf) {
            let digits: String = part
                .chars()
                .rev()
                .take_while(|c| c.is_ascii_digit() || *c == '.')
                .collect::<String>()
                .chars()
                .rev()
                .collect();
            if let Ok(v) = digits.parse::<f64>() {
                if v > max_value && v < 1_000_000.0 {
                    max_value = v;
                }
            }
        }
    }
    if max_value >= 1000.0 {
        s += 10;
    } else if max_value >= 100.0 {
        s += 7;
    } else if max_value >= 20.0 {
        s += 5;
    } else if max_value >= 5.0 {
        s += 3;
    }

    match source {
        "linuxdo" => s += 6,
        "xianbao" => s += 2,
        _ => {}
    }

    let age = (now - published_at).max(0);
    if age <= 7200 {
        s += 10;
    } else if age <= 43_200 {
        s += 6;
    } else if age <= 86_400 {
        s += 4;
    }

    s.clamp(0, 100)
}
