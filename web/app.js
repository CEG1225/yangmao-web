(() => {
  const $ = (id) => document.getElementById(id);
  const state = {
    cat: 'all',
    source: 'all',
    q: '',
    sort: 'latest',
    hours: 0,
    offset: 0,
    limit: 60,
    total: 0,
    meta: null,
    loading: false,
  };

  // ---------- 工具 ----------
  const esc = (s) =>
    String(s ?? '')
      .replace(/&/g, '&amp;')
      .replace(/</g, '&lt;')
      .replace(/>/g, '&gt;')
      .replace(/"/g, '&quot;')
      .replace(/'/g, '&#39;');

  // 所有拼进 innerHTML 的字段都先经 esc() 转义；链接只放行 http(s)，避免 javascript: 伪协议
  const safeUrl = (u) => (/^https?:\/\//i.test(String(u || '')) ? esc(u) : '#');

  const fmtNum = (n) => {
    n = Number(n || 0);
    if (n >= 10000) return (n / 10000).toFixed(1).replace(/\.0$/, '') + 'w';
    return String(n);
  };

  const pad = (n) => String(n).padStart(2, '0');

  const fmtDate = (ts) => {
    if (!ts) return '';
    const d = new Date(ts * 1000);
    const now = new Date();
    const sameYear = d.getFullYear() === now.getFullYear();
    const s = `${pad(d.getMonth() + 1)}-${pad(d.getDate())} ${pad(d.getHours())}:${pad(d.getMinutes())}`;
    return sameYear ? s : `${d.getFullYear()}-${s}`;
  };

  const timeAgo = (ts) => {
    if (!ts) return '';
    const diff = Date.now() / 1000 - ts;
    if (diff < 60) return '刚刚';
    if (diff < 3600) return `${Math.floor(diff / 60)} 分钟前`;
    if (diff < 86400) return `${Math.floor(diff / 3600)} 小时前`;
    if (diff < 86400 * 30) return `${Math.floor(diff / 86400)} 天前`;
    return fmtDate(ts);
  };

  const timeUntil = (ts) => {
    const diff = ts - Date.now() / 1000;
    if (diff <= 60) return '即将刷新';
    if (diff < 3600) return `约 ${Math.ceil(diff / 60)} 分钟后`;
    const h = Math.floor(diff / 3600);
    const m = Math.round((diff % 3600) / 60);
    return m ? `约 ${h} 小时 ${m} 分钟后` : `约 ${h} 小时后`;
  };

  const isToday = (ts) => {
    const d = new Date(ts * 1000);
    const n = new Date();
    return d.getFullYear() === n.getFullYear() && d.getMonth() === n.getMonth() && d.getDate() === n.getDate();
  };

  // ---------- API ----------
  async function api(path, opts) {
    const r = await fetch(path, opts);
    if (!r.ok) throw new Error(`HTTP ${r.status}`);
    return r.json();
  }

  async function loadMeta() {
    try {
      const m = await api('/api/meta');
      state.meta = m;
      $('statTotal').textContent = fmtNum(m.total);
      $('statToday').textContent = fmtNum(m.today_new);
      $('stat24').textContent = fmtNum(m.last_24h);
      const okSrc = (m.sources || []).filter((s) => s.last_ok).length;
      $('statSrc').textContent = `${okSrc}/${(m.sources || []).length}`;
      $('refreshHours').textContent = m.refresh_hours;

      renderTabs(m);
      renderSources(m);

      if (m.last_refresh) {
        $('status').innerHTML = `更新于 <b>${timeAgo(m.last_refresh)}</b> · 下次刷新 <b>${timeUntil(m.next_refresh)}</b>`;
      } else {
        $('status').textContent = '等待首次抓取…';
      }
      $('refreshBtn').disabled = !!m.refreshing;
      $('refreshBtn').textContent = m.refreshing ? '刷新中…' : '↻ 立即刷新';
    } catch (e) {
      $('status').textContent = '元数据加载失败';
      console.error(e);
    }
  }

  function renderTabs(m) {
    const tabs = $('tabs');
    const total = m.total || 0;
    let html = `<button class="tab ${state.cat === 'all' ? 'active' : ''}" data-cat="all">全部<span class="cnt">${fmtNum(total)}</span></button>`;
    for (const c of m.categories || []) {
      if (!c.count) continue;
      html += `<button class="tab ${state.cat === c.key ? 'active' : ''}" data-cat="${esc(c.key)}">${esc(c.name)}<span class="cnt">${fmtNum(c.count)}</span></button>`;
    }
    tabs.innerHTML = html;
    tabs.querySelectorAll('.tab').forEach((b) => {
      b.onclick = () => {
        state.cat = b.dataset.cat;
        state.offset = 0;
        renderTabs(state.meta);
        loadDeals(true);
      };
    });
  }

  function renderSources(m) {
    const box = $('sources');
    let html = `<button class="src-chip ${state.source === 'all' ? 'active' : ''}" data-src="all">全部来源</button>`;
    for (const s of m.sources || []) {
      const cls = [state.source === s.key ? 'active' : '', s.last_ok ? '' : 'err'].join(' ');
      const title = s.last_error ? `上次抓取失败：${s.last_error}` : `${s.name}`;
      html += `<button class="src-chip ${cls}" data-src="${esc(s.key)}" title="${esc(title)}"><span class="dot"></span>${esc(s.name)}<span class="n">${fmtNum(s.count || 0)}</span></button>`;
    }
    box.innerHTML = html;
    box.querySelectorAll('.src-chip').forEach((b) => {
      b.onclick = () => {
        state.source = b.dataset.src;
        state.offset = 0;
        renderSources(state.meta);
        loadDeals(true);
      };
    });
  }

  function skeleton() {
    $('list').innerHTML = Array.from({ length: 6 }).map(() => '<div class="skeleton"></div>').join('');
  }

  async function loadDeals(reset) {
    if (state.loading) return;
    state.loading = true;
    if (reset) {
      state.offset = 0;
      skeleton();
    }
    try {
      const p = new URLSearchParams();
      if (state.cat !== 'all') p.set('cat', state.cat);
      if (state.source !== 'all') p.set('source', state.source);
      if (state.q) p.set('q', state.q);
      if (state.hours) p.set('hours', state.hours);
      p.set('sort', state.sort);
      p.set('limit', state.limit);
      p.set('offset', state.offset);

      const data = await api('/api/deals?' + p.toString());
      state.total = data.total;
      if (reset) {
        $('list').innerHTML = '';
      }
      if (!data.items.length && reset) {
        $('list').innerHTML = `<div class="empty"><b>没有找到匹配的情报</b>换个关键词，或切回「全部」分类看看</div>`;
      } else {
        $('list').insertAdjacentHTML('beforeend', data.items.map(cardHtml).join(''));
      }
      state.offset += data.items.length;
      const hasMore = state.offset < data.total;
      $('moreWrap').hidden = !hasMore;
      if (hasMore) $('moreBtn').textContent = `加载更多（还有 ${data.total - state.offset} 条）`;
    } catch (e) {
      console.error(e);
      if (reset) $('list').innerHTML = `<div class="empty"><b>加载失败</b>请稍后点右上角「立即刷新」重试</div>`;
    } finally {
      state.loading = false;
    }
  }

  const boardBadge = (extra) =>
    extra && extra.board ? `<span class="tag board">${esc(extra.board)}</span>` : '';

  const priceBadge = (extra) => {
    const p = extra ? Number(extra.price) : NaN;
    if (!isFinite(p) || p <= 0) return '';
    return `<span class="tag price">¥${p % 1 === 0 ? p : p.toFixed(2)}</span>`;
  };

  function cardHtml(d) {
    const sc = Math.max(0, Math.min(100, d.score || 0));
    const cls = sc >= 80 ? 'hi' : sc >= 60 ? 'mid' : 'low';
    const todayBadge = isToday(d.first_seen) ? '<span class="tag new">今日新增</span>' : '';
    const summary = d.summary ? `<p class="summary">${esc(d.summary)}</p>` : '';
    return `<article class="card">
      <div class="score ${cls}" style="--p:${sc}" title="价值分 ${sc}"><span>${sc}</span><small>价值</small></div>
      <div class="body">
        <div class="tags">
          <span class="tag cat">${esc(d.category_name || d.category)}</span>
          <span class="tag src">${esc(d.source_name || d.source)}</span>
          ${boardBadge(d.extra)}
          ${priceBadge(d.extra)}
          ${todayBadge}
        </div>
        <h3><a href="${safeUrl(d.url)}" target="_blank" rel="noopener noreferrer">${esc(d.title)}</a></h3>
        ${summary}
        <div class="meta"><span>${timeAgo(d.published_at)}</span><span>·</span><span>${fmtDate(d.published_at)}</span></div>
      </div>
      <a class="go" href="${safeUrl(d.url)}" target="_blank" rel="noopener noreferrer">查看 →</a>
    </article>`;
  }

  // ---------- 事件 ----------
  let searchTimer = null;
  $('search').addEventListener('input', (e) => {
    clearTimeout(searchTimer);
    const v = e.target.value.trim();
    searchTimer = setTimeout(() => {
      state.q = v;
      loadDeals(true);
    }, 320);
  });

  $('sort').addEventListener('change', (e) => {
    state.sort = e.target.value;
    loadDeals(true);
  });
  $('hours').addEventListener('change', (e) => {
    state.hours = Number(e.target.value) || 0;
    loadDeals(true);
  });

  $('moreBtn').addEventListener('click', () => loadDeals(false));

  $('refreshBtn').addEventListener('click', async () => {
    const btn = $('refreshBtn');
    btn.disabled = true;
    btn.textContent = '刷新中…';
    const before = state.meta?.last_refresh || 0;
    try {
      await api('/api/refresh', { method: 'POST' });
    } catch (e) {
      console.error(e);
    }
    const started = Date.now();
    const timer = setInterval(async () => {
      await loadMeta();
      const now = state.meta?.last_refresh || 0;
      if (now > before || Date.now() - started > 60000) {
        clearInterval(timer);
        await loadMeta();
        loadDeals(true);
      }
    }, 2500);
  });

  // 后台静默同步（仅当服务端有新数据时重载）
  let lastSeenRefresh = 0;
  setInterval(async () => {
    const prev = lastSeenRefresh;
    await loadMeta();
    const cur = state.meta?.last_refresh || 0;
    if (cur && cur !== prev) {
      lastSeenRefresh = cur;
      if (prev) loadDeals(true);
    }
  }, 90000);

  // ---------- 启动 ----------
  (async () => {
    await loadMeta();
    lastSeenRefresh = state.meta?.last_refresh || 0;
    await loadDeals(true);
  })();
})();
