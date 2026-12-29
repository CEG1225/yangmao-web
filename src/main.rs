mod classify;
mod sources;

use axum::{
    extract::{Query, State},
    http::{header, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use chrono::{Local, NaiveDate, TimeZone, Utc};
use rusqlite::{params, types::Value as SqlValue, Connection};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};
use std::time::Duration;
use tokio::sync::{Mutex, RwLock};

const DEFAULT_DB: &str = "data/yangmao.db";
const DEFAULT_BIND: &str = "0.0.0.0:8097";
const DEFAULT_REFRESH_HOURS: i64 = 6;

const SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS deals (
    uid TEXT PRIMARY KEY,
    title TEXT NOT NULL,
    url TEXT NOT NULL,
    source TEXT NOT NULL,
    source_name TEXT,
    category TEXT,
    summary TEXT,
    score INTEGER DEFAULT 0,
    published_at INTEGER,
    first_seen INTEGER,
    extra TEXT
);
CREATE INDEX IF NOT EXISTS idx_deals_pub ON deals(published_at DESC);
CREATE INDEX IF NOT EXISTS idx_deals_cat ON deals(category);
CREATE TABLE IF NOT EXISTS sources (
    key TEXT PRIMARY KEY,
    name TEXT,
    last_ok INTEGER,
    last_error TEXT,
    count INTEGER DEFAULT 0,
    last_items INTEGER DEFAULT 0
);
CREATE TABLE IF NOT EXISTS meta (
    k TEXT PRIMARY KEY,
    v TEXT
);
"#;

struct AppState {
    db: Mutex<Connection>,
    http: reqwest::Client,
    refreshing: AtomicBool,
    last_refresh: RwLock<i64>,
    refresh_hours: i64,
}

#[derive(Debug, Clone, Serialize)]
struct Deal {
    uid: String,
    title: String,
    url: String,
    source: String,
    source_name: String,
    category: String,
    category_name: String,
    summary: String,
    score: i64,
    published_at: i64,
    first_seen: i64,
    extra: Option<Value>,
}

fn uid_of(source: &str, url: &str, title: &str) -> String {
    let key = if url.is_empty() {
        format!("{}|{}", source, title)
    } else {
        format!("{}|{}", source, url.split('#').next().unwrap_or(url))
    };
    let mut h = Sha256::new();
    h.update(key.as_bytes());
    let digest = h.finalize();
    let hex: String = digest.iter().map(|b| format!("{:02x}", b)).collect();
    hex[..32].to_string()
}

fn get_meta(conn: &Connection, k: &str) -> Option<String> {
    conn.query_row("SELECT v FROM meta WHERE k = ?1", params![k], |r| r.get::<_, String>(0))
        .ok()
}

fn set_meta(conn: &Connection, k: &str, v: &str) -> rusqlite::Result<()> {
    conn.execute(
        "INSERT INTO meta (k, v) VALUES (?1, ?2) ON CONFLICT(k) DO UPDATE SET v = excluded.v",
        params![k, v],
    )
    .map(|_| ())
}

fn start_of_today() -> i64 {
    let d: NaiveDate = Local::now().date_naive();
    let nd = d.and_hms_opt(0, 0, 0).unwrap();
    Local.from_local_datetime(&nd).single().map(|dt| dt.timestamp()).unwrap_or(0)
}

async fn do_refresh(state: &Arc<AppState>) -> Result<Value, String> {
    let results = sources::fetch_all(&state.http).await;
    let now = Utc::now().timestamp();
    let conn = state.db.lock().await;

    let mut report = Vec::new();
    for (key, name, res) in results {
        match res {
            Ok(items) => {
                let n = items.len();
                for it in items {
                    let uid = uid_of(it.source, &it.url, &it.title);
                    // 线报酷「微博线报 / 好单线报」以商品好价为主，未命中分类时归到「购物 / 实物」
                    let board = it
                        .extra
                        .as_ref()
                        .and_then(|e| e.get("board"))
                        .and_then(|v| v.as_str())
                        .unwrap_or("");
                    let cat = classify::classify_with_board(&it.title, &it.summary, board);
                    let sc = classify::score(&it.title, &it.summary, it.source, it.published_at, now);
                    let extra = it.extra.as_ref().map(|v| v.to_string());
                    if let Err(e) = conn.execute(
                        "INSERT INTO deals (uid,title,url,source,source_name,category,summary,score,published_at,first_seen,extra)
                         VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11)
                         ON CONFLICT(uid) DO UPDATE SET
                           title=excluded.title, summary=excluded.summary, category=excluded.category,
                           score=excluded.score, published_at=excluded.published_at, extra=excluded.extra",
                        params![uid, it.title, it.url, it.source, it.source_name, cat, it.summary, sc, it.published_at, now, extra],
                    ) {
                        eprintln!("[db] insert failed ({} {}): {e}", it.source, it.title);
                    }
                }
                let _ = conn.execute(
                    "INSERT INTO sources (key,name,last_ok,last_error,count,last_items) VALUES (?1,?2,?3,NULL,?4,?4)
                     ON CONFLICT(key) DO UPDATE SET name=excluded.name, last_ok=excluded.last_ok, last_error=NULL,
                       count=(SELECT COUNT(*) FROM deals WHERE source=?1), last_items=excluded.last_items",
                    params![key, name, now, n],
                );
                report.push(json!({"key": key, "name": name, "ok": true, "items": n}));
            }
            Err(e) => {
                let _ = conn.execute(
                    "INSERT INTO sources (key,name,last_ok,last_error,count) VALUES (?1,?2,NULL,?3,0)
                     ON CONFLICT(key) DO UPDATE SET name=excluded.name, last_error=excluded.last_error, last_items=0",
                    params![key, name, e],
                );
                report.push(json!({"key": key, "name": name, "ok": false, "error": e}));
            }
        }
    }
    let _ = set_meta(&conn, "last_refresh", &now.to_string());
    let _ = conn.execute("DELETE FROM deals WHERE published_at < ?1", params![now - 60 * 86400]);
    let total: i64 = conn.query_row("SELECT COUNT(*) FROM deals", [], |r| r.get(0)).unwrap_or(0);
    drop(conn);
    *state.last_refresh.write().await = now;
    Ok(json!({"last_refresh": now, "total": total, "sources": report}))
}

async fn run_refresh(state: Arc<AppState>) -> Result<Value, String> {
    if state.refreshing.swap(true, Ordering::SeqCst) {
        return Err("刷新进行中".into());
    }
    let res = do_refresh(&state).await;
    state.refreshing.store(false, Ordering::SeqCst);
    res
}

async fn scheduler(state: Arc<AppState>) {
    loop {
        let last = *state.last_refresh.read().await;
        let now = Utc::now().timestamp();
        let due = if last <= 0 { true } else { now - last >= state.refresh_hours * 3600 };
        if due {
            match run_refresh(state.clone()).await {
                Ok(v) => println!("[scheduler] refresh ok: {}", v["total"]),
                Err(e) => eprintln!("[scheduler] refresh err: {e}"),
            }
        }
        tokio::time::sleep(Duration::from_secs(60)).await;
    }
}

#[derive(Deserialize)]
struct DealsQuery {
    cat: Option<String>,
    q: Option<String>,
    source: Option<String>,
    sort: Option<String>,
    hours: Option<i64>,
    limit: Option<i64>,
    offset: Option<i64>,
}

async fn api_deals(State(st): State<Arc<AppState>>, Query(q): Query<DealsQuery>) -> Json<Value> {
    let conn = st.db.lock().await;
    let now = Utc::now().timestamp();

    let mut conds: Vec<String> = Vec::new();
    let mut args: Vec<SqlValue> = Vec::new();

    if let Some(cat) = q.cat.as_deref() {
        if !cat.is_empty() && cat != "all" {
            conds.push("category = ?".into());
            args.push(SqlValue::Text(cat.to_string()));
        }
    }
    if let Some(src) = q.source.as_deref() {
        if !src.is_empty() && src != "all" {
            conds.push("source = ?".into());
            args.push(SqlValue::Text(src.to_string()));
        }
    }
    if let Some(kw) = q.q.as_deref() {
        let kw = kw.trim();
        if !kw.is_empty() {
            conds.push("(title LIKE ? OR summary LIKE ?)".into());
            let like = format!("%{}%", kw);
            args.push(SqlValue::Text(like.clone()));
            args.push(SqlValue::Text(like));
        }
    }
    if let Some(h) = q.hours {
        if h > 0 {
            conds.push("published_at >= ?".into());
            args.push(SqlValue::Integer(now - h * 3600));
        }
    }
    let where_sql = if conds.is_empty() { "1=1".to_string() } else { conds.join(" AND ") };

    let total: i64 = conn
        .query_row(
            &format!("SELECT COUNT(*) FROM deals WHERE {where_sql}"),
            rusqlite::params_from_iter(args.iter()),
            |r| r.get(0),
        )
        .unwrap_or(0);

    let order_sql = match q.sort.as_deref() {
        Some("score") => "ORDER BY score DESC, published_at DESC",
        Some("old") => "ORDER BY published_at ASC",
        _ => "ORDER BY published_at DESC, score DESC",
    };
    let limit = q.limit.unwrap_or(120).clamp(1, 500);
    let offset = q.offset.unwrap_or(0).max(0);

    let sql = format!(
        "SELECT uid,title,url,source,source_name,category,summary,score,published_at,first_seen,extra
         FROM deals WHERE {where_sql} {order_sql} LIMIT ? OFFSET ?"
    );
    let mut args2 = args.clone();
    args2.push(SqlValue::Integer(limit));
    args2.push(SqlValue::Integer(offset));

    let mut items = Vec::new();
    if let Ok(mut stmt) = conn.prepare(&sql) {
        if let Ok(rows) = stmt.query_map(rusqlite::params_from_iter(args2.iter()), |r| {
            let extra_txt: Option<String> = r.get(10)?;
            Ok(Deal {
                uid: r.get(0)?,
                title: r.get(1)?,
                url: r.get(2)?,
                source: r.get(3)?,
                source_name: r.get(4).unwrap_or_default(),
                category: r.get(5).unwrap_or_else(|_| "other".into()),
                category_name: String::new(),
                summary: r.get(6).unwrap_or_default(),
                score: r.get(7).unwrap_or(0),
                published_at: r.get(8).unwrap_or(0),
                first_seen: r.get(9).unwrap_or(0),
                extra: extra_txt.and_then(|t| serde_json::from_str(&t).ok()),
            })
        }) {
            for row in rows.flatten() {
                let mut d = row;
                d.category_name = classify::cat_name(&d.category).to_string();
                items.push(d);
            }
        }
    }

    Json(json!({ "total": total, "limit": limit, "offset": offset, "items": items }))
}

async fn api_meta(State(st): State<Arc<AppState>>) -> Json<Value> {
    let conn = st.db.lock().await;
    let now = Utc::now().timestamp();
    let last = *st.last_refresh.read().await;

    let total: i64 = conn.query_row("SELECT COUNT(*) FROM deals", [], |r| r.get(0)).unwrap_or(0);
    let today_new: i64 = conn
        .query_row("SELECT COUNT(*) FROM deals WHERE first_seen >= ?1", params![start_of_today()], |r| r.get(0))
        .unwrap_or(0);
    let day_ago = conn
        .query_row("SELECT COUNT(*) FROM deals WHERE published_at >= ?1", params![now - 86400], |r| r.get(0))
        .unwrap_or(0);

    let mut cats = Vec::new();
    for (key, name) in classify::CATEGORIES {
        let n: i64 = conn
            .query_row("SELECT COUNT(*) FROM deals WHERE category = ?1", params![key], |r| r.get(0))
            .unwrap_or(0);
        cats.push(json!({"key": key, "name": name, "count": n}));
    }

    let mut srcs = Vec::new();
    for (key, name) in sources::SOURCES {
        let row: Option<(Option<i64>, Option<String>, i64, i64)> = conn
            .query_row(
                "SELECT last_ok, last_error, count, last_items FROM sources WHERE key = ?1",
                params![key],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .ok();
        let (last_ok, last_error, count, last_items) = row.unwrap_or((None, None, 0, 0));
        srcs.push(json!({
            "key": key, "name": name, "last_ok": last_ok, "last_error": last_error,
            "count": count, "last_items": last_items,
        }));
    }

    let next_refresh = if last > 0 { last + st.refresh_hours * 3600 } else { now };

    Json(json!({
        "total": total,
        "today_new": today_new,
        "last_24h": day_ago,
        "categories": cats,
        "sources": srcs,
        "last_refresh": last,
        "next_refresh": next_refresh,
        "refresh_hours": st.refresh_hours,
        "refreshing": st.refreshing.load(Ordering::SeqCst),
        "now": now,
    }))
}

async fn api_refresh(State(st): State<Arc<AppState>>) -> Json<Value> {
    if st.refreshing.load(Ordering::SeqCst) {
        return Json(json!({"started": false, "msg": "刷新进行中"}));
    }
    let s = st.clone();
    tokio::spawn(async move {
        match run_refresh(s).await {
            Ok(v) => println!("[manual] refresh ok: {}", v["total"]),
            Err(e) => eprintln!("[manual] refresh err: {e}"),
        }
    });
    Json(json!({"started": true}))
}

fn static_resp(body: &'static str, ctype: &'static str) -> Response {
    (
        StatusCode::OK,
        [
            (header::CONTENT_TYPE, ctype),
            (header::CACHE_CONTROL, "no-store"),
        ],
        body,
    )
        .into_response()
}

async fn index() -> Response {
    static_resp(include_str!("../web/index.html"), "text/html; charset=utf-8")
}
async fn app_js() -> Response {
    static_resp(include_str!("../web/app.js"), "application/javascript; charset=utf-8")
}
async fn style_css() -> Response {
    static_resp(include_str!("../web/style.css"), "text/css; charset=utf-8")
}
async fn favicon() -> Response {
    static_resp(include_str!("../web/favicon.svg"), "image/svg+xml")
}
async fn healthz() -> &'static str {
    "ok"
}

#[tokio::main]
async fn main() {
    let db_path = std::env::var("DB_PATH").unwrap_or_else(|_| DEFAULT_DB.to_string());
    let bind = std::env::var("BIND_ADDR").unwrap_or_else(|_| DEFAULT_BIND.to_string());
    let refresh_hours: i64 = std::env::var("REFRESH_HOURS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(DEFAULT_REFRESH_HOURS);

    if let Some(parent) = std::path::Path::new(&db_path).parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let conn = Connection::open(&db_path).expect("open sqlite db");
    conn.execute_batch("PRAGMA journal_mode=WAL; PRAGMA synchronous=NORMAL;").ok();
    conn.execute_batch(SCHEMA).expect("init schema");

    let last_refresh: i64 = get_meta(&conn, "last_refresh").and_then(|v| v.parse().ok()).unwrap_or(0);

    // 维护模式：RECLASSIFY=1 时按当前规则重算所有条目的分类与分数后退出
    if std::env::var("RECLASSIFY").map(|v| v != "0").unwrap_or(false) {
        let now = Utc::now().timestamp();
        let rows: Vec<(String, String, String, String, Option<String>, i64)> = {
            let mut stmt = conn
                .prepare("SELECT uid, title, summary, source, extra, published_at FROM deals")
                .expect("prepare");
            let mapped = stmt
                .query_map([], |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, Option<String>>(2)?.unwrap_or_default(),
                        r.get::<_, String>(3)?,
                        r.get::<_, Option<String>>(4)?,
                        r.get::<_, i64>(5)?,
                    ))
                })
                .expect("query");
            mapped.filter_map(|r| r.ok()).collect()
        };
        let mut n = 0usize;
        for (uid, title, summary, source, extra, published_at) in rows {
            let board = extra
                .as_deref()
                .and_then(|e| serde_json::from_str::<Value>(e).ok())
                .and_then(|v| v.get("board").and_then(|b| b.as_str()).map(|s| s.to_string()))
                .unwrap_or_default();
            let cat = classify::classify_with_board(&title, &summary, &board);
            let sc = classify::score(&title, &summary, &source, published_at, now);
            let _ = conn.execute("UPDATE deals SET category = ?1, score = ?2 WHERE uid = ?3", params![cat, sc, uid]);
            n += 1;
        }
        println!("reclassified {n} rows");
        return;
    }

    let http = reqwest::Client::builder()
        .timeout(Duration::from_secs(30))
        .user_agent(sources::UA)
        .build()
        .expect("build http client");

    let state = Arc::new(AppState {
        db: Mutex::new(conn),
        http,
        refreshing: AtomicBool::new(false),
        last_refresh: RwLock::new(last_refresh),
        refresh_hours,
    });

    // 启动时若数据过期（>30 分钟）就立刻抓一轮
    if Utc::now().timestamp() - last_refresh > 1800 {
        let s = state.clone();
        tokio::spawn(async move {
            match run_refresh(s).await {
                Ok(v) => println!("[startup] refresh ok: {}", v["total"]),
                Err(e) => eprintln!("[startup] refresh err: {e}"),
            }
        });
    }

    {
        let s = state.clone();
        tokio::spawn(async move { scheduler(s).await; });
    }

    let app = Router::new()
        .route("/", get(index))
        .route("/app.js", get(app_js))
        .route("/style.css", get(style_css))
        .route("/favicon.svg", get(favicon))
        .route("/healthz", get(healthz))
        .route("/api/meta", get(api_meta))
        .route("/api/deals", get(api_deals))
        .route("/api/refresh", post(api_refresh))
        .fallback(get(index))
        .layer(tower_http::cors::CorsLayer::permissive())
        .with_state(state);

    let listener = tokio::net::TcpListener::bind(&bind).await.expect("bind");
    println!("yangmao-web listening on http://{bind}  db={db_path}  refresh_hours={refresh_hours}");
    axum::serve(listener, app).await.expect("server");
}
