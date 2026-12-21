"use strict";
// PAT dashboard — 5 pages: today's dashboard / analytics / todo / notes / semantic search.
// Color palette + hash mirror the TUI theme (src/tui/mod.rs `mod theme`).
const $ = (s) => document.querySelector(s);

const PALETTE = ["#4f8ef7", "#f76e6e", "#5bc98c", "#e8b84d", "#b07ce8", "#4dc3e8", "#e87cb0", "#8ce84d"];
const DOW = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
const VIEWS = ["dashboard", "analytics", "todo", "notes", "search"];

const state = {
  view: "dashboard",
  from: "", to: "", participant: "",
  activities: [], categories: [], stats: null, editing: null,
};

// ---- helpers ---------------------------------------------------------------
function pad(n) { return String(n).padStart(2, "0"); }
function ymd(d) { return d.getFullYear() + "-" + pad(d.getMonth() + 1) + "-" + pad(d.getDate()); }
function daysAgo(n) { const d = new Date(); d.setDate(d.getDate() - n); return d; }
function formatRange() {
  const f = new Date(state.from + "T00:00:00"), t = new Date(state.to + "T00:00:00");
  const opt = { month: "short", day: "numeric" };
  return f.toLocaleDateString(undefined, opt) + " – " + t.toLocaleDateString(undefined, { ...opt, year: "numeric" });
}
function setRange(fromD, toD) {
  state.from = ymd(fromD); state.to = ymd(toD);
  $("#from").value = state.from; $("#to").value = state.to;
  $("#range-note").textContent = formatRange();
}
function colorFor(name) {
  let h = 0;
  for (const c of name) h = (h * 31 + c.charCodeAt(0)) >>> 0;
  return PALETTE[h % PALETTE.length];
}
function minutesOf(iso) { const d = new Date(iso); return d.getHours() * 60 + d.getMinutes(); }
function fmtDur(mins) {
  mins = Math.round(mins);
  const h = Math.floor(mins / 60), m = mins % 60;
  if (h && m) return h + "h " + m + "m";
  if (h) return h + "h";
  return m + "m";
}
function escapeHtml(s) {
  return String(s).replace(/[&<>"']/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" }[c]));
}

// ---- page switching (hash-routed, so pages are refresh/shareable) -----------
function showView(name, pushHash = true) {
  if (!VIEWS.includes(name)) name = "dashboard";
  state.view = name;
  document.querySelectorAll(".view").forEach((v) => v.classList.toggle("active", v.id === "view-" + name));
  document.querySelectorAll(".tab").forEach((t) => t.classList.toggle("active", t.dataset.view === name));
  if (pushHash && location.hash !== "#" + name) location.hash = "#" + name;
  if (name === "dashboard") loadDashboard();
  else if (name === "analytics") loadAnalytics();
  else if (name === "todo") loadTodos();
  else if (name === "notes") loadNotes();
  else $("#search-q").focus();
}

// ---- page 1: today dashboard -------------------------------------------------
async function loadDashboard() {
  const today = ymd(new Date());
  const q = "from=" + today + "&to=" + today;
  const [acts, stats, cats] = await Promise.all([
    fetch("/api/activities?" + q).then((r) => r.json()),
    fetch("/api/stats?" + q).then((r) => r.json()),
    // the editor's category select needs the category list on EVERY page,
    // not just analytics — without this the select renders empty off-dashboard
    fetch("/api/categories").then((r) => r.json()),
  ]);
  state.categories = cats;
  $("#today-note").textContent = new Date().toLocaleDateString(undefined, {
    weekday: "long", month: "short", day: "numeric", year: "numeric",
  });
  renderStats($("#dash-cards"), acts, stats);
  renderTimeline($("#dash-timeline"), acts, today, today, null);
  renderNowPanel(acts);
  renderTodaySummary(acts, stats);
  renderTodayList(acts);
}

function renderStats(box, activities, stats) {
  const cards = [
    { value: fmtDur(stats.total_minutes), label: "total time", accent: "#4f8ef7" },
    { value: activities.length ? "1" : "0", label: "active days", accent: "#5bc98c" },
    { value: activities.length, label: "activities", accent: "#b07ce8" },
    { value: stats.by_category.length, label: "categories", accent: "#e8b84d" },
  ];
  box.innerHTML = cards.map((c) =>
    '<div class="stat-card" style="--card-accent:' + c.accent + '">' +
    '<div class="stat-value">' + escapeHtml(String(c.value)) + "</div>" +
    '<div class="stat-label">' + c.label + "</div></div>"
  ).join("");
}

// ---- hour axis ------------------------------------------------------------------
function renderAxis(box) {
  box.innerHTML = '<div class="axis-spacer"></div><div class="axis-ticks"></div>';
  const ticks = box.querySelector(".axis-ticks");
  for (let h = 0; h <= 24; h += 3) {
    const t = document.createElement("span");
    t.style.left = (h / 24 * 100) + "%";
    t.textContent = h === 24 ? "24" : pad(h);
    ticks.appendChild(t);
  }
}

// ---- timeline (shared by dashboard = today, analytics = range) -------------------
function renderTimeline(box, activities, from, to, participant) {
  box.innerHTML = "";
  const startDate = new Date(from + "T00:00:00"), endDate = new Date(to + "T00:00:00");
  const byDay = {};
  for (const a of activities) {
    const day = ymd(new Date(a.start_time));
    (byDay[day] = byDay[day] || []).push(a);
  }
  for (let d = new Date(startDate); d <= endDate; d.setDate(d.getDate() + 1)) {
    const key = ymd(d);
    const acts = byDay[key] || [];
    const row = document.createElement("div");
    const isToday = key === ymd(new Date());
    row.className = "day-row" + (acts.length ? "" : " is-leave") + (isToday ? " is-today" : "");
    const label = document.createElement("div");
    label.className = "day-label";
    label.innerHTML =
      '<span class="day-dow">' + DOW[d.getDay()] + "</span>" +
      '<span class="day-date">' + d.toLocaleDateString(undefined, { month: "short", day: "numeric" }) + "</span>" +
      (isToday ? '<span class="day-today-tag">Today</span>' : "");
    row.appendChild(label);
    const track = document.createElement("div");
    track.className = "day-track";
    for (const a of acts) {
      const block = document.createElement("div");
      block.className = "block";
      const startM = minutesOf(a.start_time);
      const endM = a.end_time ? minutesOf(a.end_time) : 1440; // open activity clamps to end of day
      block.style.left = (startM / 1440 * 100) + "%";
      block.style.width = Math.max((endM - startM) / 1440 * 100, 0.8) + "%";
      block.style.background = colorFor(a.category);
      if (!a.end_time) block.classList.add("active");
      const lab = document.createElement("span");
      lab.className = "block-label";
      lab.textContent = a.category;
      block.appendChild(lab);
      block.title = a.category +
        (a.participants.length ? " · " + a.participants.join(", ") : "") +
        (a.description ? " — " + a.description : "") +
        (a.end_time ? "" : " (active)");
      if (participant) {
        if (a.participants.includes(participant)) block.classList.add("highlight");
        else block.classList.add("dimmed");
      }
      block.addEventListener("click", () => openEditor(a));
      track.appendChild(block);
    }
    if (isToday) {
      // Current-time indicator on today's row
      const now = new Date();
      const line = document.createElement("div");
      line.className = "now-line";
      line.style.left = ((now.getHours() * 60 + now.getMinutes()) / 1440 * 100) + "%";
      track.appendChild(line);
    }
    if (!acts.length) {
      // spec §6.1: days with nothing logged are Leave days
      const leave = document.createElement("span");
      leave.className = "leave";
      leave.textContent = "Leave / off";
      track.appendChild(leave);
    }
    row.appendChild(track);
    box.appendChild(row);
  }
}

// ---- page 2: analytics -------------------------------------------------------------
async function loadAnalytics() {
  const q = "from=" + state.from + "&to=" + state.to;
  const [acts, stats, collab, cats] = await Promise.all([
    fetch("/api/activities?" + q).then((r) => r.json()),
    fetch("/api/stats?" + q).then((r) => r.json()),
    fetch("/api/collaborators?" + q).then((r) => r.json()),
    fetch("/api/categories").then((r) => r.json()),
  ]);
  state.activities = acts;
  state.categories = cats;
  state.stats = stats;
  $("#range-note").textContent = formatRange();
  renderAnalyticsTimeline();
  renderBreakdown(stats);
  renderCollab(collab);
  renderAnalyticsSummary(stats, acts, state.from, state.to);
  renderTrend(acts, state.from, state.to);
  renderInsights(stats, acts);
}

function renderAnalyticsTimeline() {
  renderTimeline($("#timeline"), state.activities, state.from, state.to, state.participant || null);
}

// ---- dashboard: now panel / today summary / today list ----------------------
function fmtHM(d) { return pad(d.getHours()) + ":" + pad(d.getMinutes()); }

function renderNowPanel(acts) {
  const box = $("#now-panel");
  const now = new Date();
  const pct = Math.round((now.getHours() * 60 + now.getMinutes()) / 1440 * 100);
  const open = acts.find((a) => !a.end_time);
  const ended = acts.find((a) => a.is_day_end);
  let status;
  if (open) {
    const start = new Date(open.start_time);
    status =
      '<div class="now-status"><span class="pulse"></span><div>' +
      '<div class="now-title">In progress · ' + escapeHtml(open.category) + "</div>" +
      '<div class="now-sub">since ' + fmtHM(start) + " · running " + fmtDur((now - start) / 60000) + "</div>" +
      "</div></div>";
  } else if (ended && ended.end_time) {
    status =
      '<div class="now-status"><span class="status-check">✓</span><div>' +
      '<div class="now-title">Day wrapped up</div>' +
      '<div class="now-sub">ended at ' + fmtHM(new Date(ended.end_time)) + "</div>" +
      "</div></div>";
  } else if (acts.length) {
    status =
      '<div class="now-status"><span class="status-idle">◐</span><div>' +
      '<div class="now-title">No active session</div>' +
      '<div class="now-sub">day not ended yet</div>' +
      "</div></div>";
  } else {
    status =
      '<div class="now-status"><span class="status-idle">○</span><div>' +
      '<div class="now-title">Nothing logged yet</div>' +
      '<div class="now-sub">run <code>pat</code> to start today</div>' +
      "</div></div>";
  }
  box.innerHTML =
    status +
    '<div class="day-progress"><div class="progress"><div class="progress-fill" style="width:' + pct + '%"></div></div>' +
    '<div class="progress-label">' + pct + "% of the day elapsed</div></div>";
}

function renderTodaySummary(acts, stats) {
  const box = $("#today-summary");
  const chips = stats.by_category.map(
    ([cat, mins]) =>
      '<span class="cat-chip"><span class="dot" style="background:' + colorFor(cat) + '"></span>' +
      escapeHtml(cat) + " · " + fmtDur(mins) + "</span>"
  ).join("");
  box.innerHTML =
    '<div class="sum-rows">' +
    '<div class="sum-row"><span class="sum-val">' + fmtDur(stats.total_minutes) + '</span><span class="sum-label">tracked today</span></div>' +
    '<div class="sum-row"><span class="sum-val">' + acts.length + '</span><span class="sum-label">sessions</span></div>' +
    "</div>" +
    (chips ? '<div class="cat-chips">' + chips + "</div>" : '<div class="empty">No categories yet</div>');
}

function renderTodayList(acts) {
  const box = $("#today-list");
  if (!acts.length) {
    box.innerHTML = '<div class="empty">Nothing logged today yet — run <code>pat</code> in your terminal.</div>';
    return;
  }
  box.innerHTML = "";
  for (const a of acts) {
    const start = new Date(a.start_time);
    const row = document.createElement("div");
    row.className = "tl-row";
    const timeStr = a.end_time ? fmtHM(start) + " – " + fmtHM(new Date(a.end_time)) : fmtHM(start) + " →";
    const durStr = a.end_time ? fmtDur((new Date(a.end_time) - start) / 60000) : "running";
    row.innerHTML =
      '<span class="dot" style="background:' + colorFor(a.category) + '"></span>' +
      '<span class="tl-cat">' + escapeHtml(a.category) + "</span>" +
      '<span class="tl-time">' + timeStr + "</span>" +
      '<span class="tl-desc">' + escapeHtml(a.description || (a.participants.length ? "with " + a.participants.join(", ") : "")) + "</span>" +
      '<span class="tl-dur' + (a.end_time ? "" : " running") + '">' + durStr + "</span>";
    row.title = "Click to edit";
    row.addEventListener("click", () => openEditor(a));
    box.appendChild(row);
  }
}

// ---- page · todo ----------------------------------------------------------------
function fmtDateTime(iso) {
  return new Date(iso).toLocaleString(undefined, { month: "short", day: "numeric", hour: "2-digit", minute: "2-digit" });
}

async function loadTodos() {
  const todos = await fetch("/api/todos").then((r) => r.json());
  const box = $("#todo-list");
  if (!Array.isArray(todos) || !todos.length) {
    box.innerHTML = '<div class="empty">No todos yet — add your first one above.</div>';
    return;
  }
  box.innerHTML = "";
  for (const t of todos) {
    const row = document.createElement("div");
    row.className = "todo-row" + (t.completed_at ? " done" : "");
    const cb = document.createElement("input");
    cb.type = "checkbox";
    cb.checked = !!t.completed_at;
    cb.title = t.completed_at ? "Reopen" : "Mark complete";
    cb.addEventListener("change", () => toggleTodo(t.id, cb.checked));
    const main = document.createElement("div");
    main.className = "todo-main";
    const meta = t.completed_at
      ? "added " + fmtDateTime(t.created_at) + " · completed " + fmtDateTime(t.completed_at) +
        " (took " + fmtDur((new Date(t.completed_at) - new Date(t.created_at)) / 60000) + ")"
      : "added " + fmtDateTime(t.created_at);
    main.innerHTML =
      '<div class="todo-text">' + escapeHtml(t.content) + "</div>" +
      '<div class="todo-meta">' + meta + "</div>";
    const del = document.createElement("button");
    del.className = "icon-btn";
    del.textContent = "×";
    del.title = "Delete todo";
    del.addEventListener("click", () => deleteTodo(t.id));
    row.appendChild(cb);
    row.appendChild(main);
    row.appendChild(del);
    box.appendChild(row);
  }
}

async function onAddTodo(e) {
  e.preventDefault();
  const input = $("#todo-input");
  const content = input.value.trim();
  if (!content) return;
  await fetch("/api/todos", {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify({ content }),
  });
  input.value = "";
  loadTodos();
}
async function toggleTodo(id, completed) {
  await fetch("/api/todos/" + id, {
    method: "PATCH",
    headers: { "content-type": "application/json" },
    body: JSON.stringify({ completed }),
  });
  loadTodos();
}
async function deleteTodo(id) {
  await fetch("/api/todos/" + id, { method: "DELETE" });
  loadTodos();
}

// ---- page · notes ------------------------------------------------------------------
let notesFilter = "";
let highlightNoteId = null; // set when arriving from a semantic-search hit
let viewerNote = null;

function noteMatches(n, q) {
  if (!q) return true;
  if (q.startsWith("#")) return String(n.id) === q.slice(1).trim();
  const s = q.toLowerCase();
  return n.content.toLowerCase().includes(s) || String(n.id).includes(s);
}

async function loadNotes() {
  const notes = await fetch("/api/notes").then((r) => r.json());
  const box = $("#notes-list");
  const all = Array.isArray(notes) ? notes : [];
  const q = notesFilter.trim();
  const list = all.filter((n) => noteMatches(n, q));
  if (!list.length) {
    box.innerHTML = q
      ? '<div class="empty">No notes match “' + escapeHtml(q) + '”.</div>'
      : '<div class="empty">No notes yet — write your first one above.</div>';
    highlightNoteId = null;
    return;
  }
  box.innerHTML = "";
  for (const n of list) {
    const row = document.createElement("div");
    row.className = "note-row";
    row.dataset.id = n.id;
    const main = document.createElement("div");
    main.className = "note-main";
    const body = document.createElement("div");
    body.className = "note-body";
    body.textContent = n.content;
    const meta = document.createElement("div");
    meta.className = "note-meta";
    meta.textContent =
      "#" + n.id + " · added " + fmtDateTime(n.created_at) +
      (n.updated_at ? " · edited " + fmtDateTime(n.updated_at) : "");
    main.appendChild(body);
    main.appendChild(meta);
    // click opens the full-size reader — unless the user is selecting text
    // or the tile is already being edited in place
    main.addEventListener("click", () => {
      if (row.querySelector(".note-edit")) return;
      if (window.getSelection().toString()) return;
      openNoteViewer(n);
    });
    const actions = document.createElement("div");
    actions.className = "note-actions";
    const editBtn = document.createElement("button");
    editBtn.className = "icon-btn";
    editBtn.textContent = "✎";
    editBtn.title = "Edit note";
    editBtn.addEventListener("click", () => startNoteEdit(row, n));
    const delBtn = document.createElement("button");
    delBtn.className = "icon-btn";
    delBtn.textContent = "×";
    delBtn.title = "Delete note";
    delBtn.addEventListener("click", () => deleteNote(n.id));
    actions.appendChild(editBtn);
    actions.appendChild(delBtn);
    row.appendChild(main);
    row.appendChild(actions);
    box.appendChild(row);
  }
  // a note we arrived from semantic search: ring it and scroll it into view
  if (highlightNoteId != null) {
    const hit = box.querySelector('.note-row[data-id="' + highlightNoteId + '"]');
    if (hit) {
      hit.classList.add("note-highlight");
      hit.scrollIntoView({ block: "nearest" });
    }
    highlightNoteId = null;
  }
}

function highlightNote(id) {
  highlightNoteId = id;
  showView("notes");
}

function openNoteViewer(n) {
  viewerNote = n;
  highlightNoteId = null;
  $("#nv-title").textContent = "Note #" + n.id;
  $("#nv-content").textContent = n.content;
  $("#nv-meta").textContent =
    "added " + fmtDateTime(n.created_at) +
    (n.updated_at ? " · edited " + fmtDateTime(n.updated_at) : "");
  $("#note-viewer").classList.remove("hidden");
}
function closeNoteViewer() {
  $("#note-viewer").classList.add("hidden");
  viewerNote = null;
}
function editNoteFromViewer() {
  const n = viewerNote;
  closeNoteViewer();
  if (!n) return;
  const row = document.querySelector('.note-row[data-id="' + n.id + '"]');
  if (row) {
    row.scrollIntoView({ block: "nearest" });
    startNoteEdit(row, n);
  }
}

function onNotesFilterInput(e) {
  notesFilter = e.target.value;
  highlightNoteId = null;
  $("#notes-filter-clear").classList.toggle("hidden", !notesFilter);
  loadNotes();
}
function clearNotesFilter() {
  $("#notes-filter-input").value = "";
  notesFilter = "";
  $("#notes-filter-clear").classList.add("hidden");
  loadNotes();
}

function startNoteEdit(row, n) {
  const body = row.querySelector(".note-body");
  const ta = document.createElement("textarea");
  ta.className = "note-edit";
  ta.rows = 3;
  ta.value = n.content;
  const save = document.createElement("button");
  save.className = "primary";
  save.textContent = "Save";
  save.addEventListener("click", async () => {
    const content = ta.value.trim();
    if (!content) return;
    await fetch("/api/notes/" + n.id, {
      method: "PUT",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ content }),
    });
    loadNotes();
  });
  body.replaceWith(ta);
  row.querySelector(".note-actions").replaceChildren(save);
}

async function onAddNote(e) {
  e.preventDefault();
  const input = $("#note-input");
  const content = input.value.trim();
  if (!content) return;
  await fetch("/api/notes", {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify({ content }),
  });
  input.value = "";
  loadNotes();
}
async function deleteNote(id) {
  await fetch("/api/notes/" + id, { method: "DELETE" });
  loadNotes();
}

// ---- analytics: summary strip / daily trend / insights -----------------------
function dayMinutesMap(activities) {
  const map = {};
  for (const a of activities) {
    if (!a.end_time) continue;
    const day = ymd(new Date(a.start_time));
    const mins = Math.round((new Date(a.end_time) - new Date(a.start_time)) / 60000);
    map[day] = (map[day] || 0) + Math.max(mins, 0);
  }
  return map;
}

function cardHtml(c) {
  return '<div class="stat-card" style="--card-accent:' + c.accent + '">' +
    '<div class="stat-value' + (c.small ? " small" : "") + '">' + escapeHtml(String(c.value)) + "</div>" +
    '<div class="stat-label">' + c.label + "</div></div>";
}

function renderAnalyticsSummary(stats, activities, from, to) {
  const box = $("#analytics-summary");
  const dayCount = Math.max(1, Math.round((new Date(to) - new Date(from)) / 86400000) + 1);
  const map = dayMinutesMap(activities);
  let busiestDay = null, busiestMins = 0;
  for (const [day, mins] of Object.entries(map)) {
    if (mins > busiestMins) { busiestMins = mins; busiestDay = day; }
  }
  const busiest = busiestDay
    ? new Date(busiestDay + "T00:00:00").toLocaleDateString(undefined, { weekday: "short", month: "short", day: "numeric" }) + " · " + fmtDur(busiestMins)
    : "—";
  box.innerHTML = [
    { value: fmtDur(stats.total_minutes), label: "total time", accent: "#4f8ef7" },
    { value: fmtDur(stats.total_minutes / dayCount), label: "daily average", accent: "#4dc3e8" },
    { value: busiest, label: "busiest day", accent: "#e8b84d", small: true },
    { value: activities.length, label: "activities", accent: "#b07ce8" },
  ].map(cardHtml).join("");
}

function renderTrend(activities, from, to) {
  const box = $("#trend");
  box.innerHTML = "";
  const map = dayMinutesMap(activities);
  const max = Math.max(1, ...Object.values(map));
  const fromD = new Date(from + "T00:00:00"), toD = new Date(to + "T00:00:00");
  const days = Math.round((toD - fromD) / 86400000) + 1;
  const labelEvery = days > 14 ? 5 : days > 7 ? 2 : 1;
  const wrap = document.createElement("div");
  wrap.className = "trend";
  let i = 0;
  for (let d = new Date(fromD); d <= toD; d.setDate(d.getDate() + 1), i++) {
    const key = ymd(d);
    const mins = map[key] || 0;
    const col = document.createElement("div");
    col.className = "trend-col";
    const bar = document.createElement("div");
    bar.className = "trend-bar" + (mins ? "" : " zero") + (key === ymd(new Date()) ? " today" : "");
    bar.style.height = mins ? Math.max((mins / max) * 100, 4) + "%" : "3px";
    bar.title = d.toLocaleDateString(undefined, { month: "short", day: "numeric" }) + " · " + (mins ? fmtDur(mins) : "leave");
    col.appendChild(bar);
    const lab = document.createElement("span");
    lab.className = "trend-label";
    lab.textContent = i % labelEvery === 0 ? String(d.getDate()) : "";
    col.appendChild(lab);
    wrap.appendChild(col);
  }
  box.appendChild(wrap);
}

function renderInsights(stats, activities) {
  const box = $("#insights");
  const items = [];
  const closed = activities.filter((a) => a.end_time);
  if (stats.by_category.length && stats.total_minutes) {
    const sorted = [...stats.by_category].sort((a, b) => b[1] - a[1]);
    const [cat, mins] = sorted[0];
    const pct = Math.round((mins / stats.total_minutes) * 100);
    items.push({ icon: "▰", color: colorFor(cat), text: "<b>" + escapeHtml(cat) + "</b> leads with " + pct + "% of your time (" + fmtDur(mins) + ")" });
  }
  if (closed.length) {
    let longest = closed[0];
    for (const a of closed) {
      if (new Date(a.end_time) - new Date(a.start_time) > new Date(longest.end_time) - new Date(longest.start_time)) longest = a;
    }
    const dur = (new Date(longest.end_time) - new Date(longest.start_time)) / 60000;
    items.push({ icon: "⬈", color: "var(--accent)", text: "Longest session: <b>" + escapeHtml(longest.category) + "</b> — " + fmtDur(dur) + " on " + new Date(longest.start_time).toLocaleDateString(undefined, { month: "short", day: "numeric" }) });
    items.push({ icon: "◷", color: "var(--success)", text: "Average session: <b>" + fmtDur(stats.total_minutes / closed.length) + "</b> across " + closed.length + " sessions" });
  }
  const map = dayMinutesMap(activities);
  let bd = null, bm = 0;
  for (const [day, mins] of Object.entries(map)) if (mins > bm) { bm = mins; bd = day; }
  if (bd) {
    items.push({ icon: "★", color: "var(--warn)", text: "Busiest day: <b>" + new Date(bd + "T00:00:00").toLocaleDateString(undefined, { weekday: "long", month: "short", day: "numeric" }) + "</b> — " + fmtDur(bm) });
  }
  if (!items.length) {
    box.innerHTML = '<div class="empty">Not enough data yet — log some activities and check back.</div>';
    return;
  }
  box.innerHTML = items.map(
    (it) =>
      '<div class="insight-row" style="--insight-color:' + it.color + '"><span class="insight-icon">' + it.icon + "</span><span>" + it.text + "</span></div>"
  ).join("");
}

// ---- spec §6.2: breakdown (stacked bar + legend) ------------------------------------
function renderBreakdown(stats) {
  const box = $("#breakdown");
  box.innerHTML = "";
  const total = stats.total_minutes;
  if (!total || !stats.by_category.length) {
    box.innerHTML = '<div class="empty">No completed activities in this range yet.</div>';
    return;
  }
  // One continuous stacked bar: each category is a proportional segment.
  const bar = document.createElement("div");
  bar.className = "stack-bar";
  for (const [cat, mins] of stats.by_category) {
    const seg = document.createElement("div");
    seg.className = "stack-seg";
    seg.style.width = (mins / total * 100) + "%";
    seg.style.background = colorFor(cat);
    seg.title = cat + " — " + fmtDur(mins) + " (" + Math.round((mins / total) * 100) + "%)";
    bar.appendChild(seg);
  }
  box.appendChild(bar);
  const totalLine = document.createElement("div");
  totalLine.className = "stack-total";
  totalLine.textContent = "Total tracked · " + fmtDur(total) + " across " + stats.by_category.length + " categories";
  box.appendChild(totalLine);
  const legend = document.createElement("div");
  legend.className = "legend";
  for (const [cat, mins] of stats.by_category) {
    const pct = Math.round((mins / total) * 100);
    legend.innerHTML +=
      '<div class="legend-row"><span class="dot" style="background:' + colorFor(cat) + '"></span>' +
      '<span class="legend-name">' + escapeHtml(cat) + "</span>" +
      '<span class="legend-val">' + fmtDur(mins) + " · " + pct + "%</span></div>";
  }
  box.appendChild(legend);
}

// ---- spec §6.3: collaborators ----------------------------------------------------------
function renderCollab(list) {
  const box = $("#collaborators");
  box.innerHTML = "";
  if (!list.length) {
    box.innerHTML = '<div class="empty">No participants logged yet.</div>';
    return;
  }
  const max = Math.max(...list.map((p) => p.minutes));
  list.forEach((p, i) => {
    const row = document.createElement("div");
    row.className = "collab-row";
    const initials = p.name.trim().split(/\s+/).map((w) => w[0]).slice(0, 2).join("").toUpperCase();
    row.innerHTML =
      '<span class="rank">' + (i + 1) + "</span>" +
      '<span class="avatar" style="background:' + colorFor(p.name) + '">' + escapeHtml(initials) + "</span>" +
      '<span class="collab-main"><span class="collab-name">' + escapeHtml(p.name) + "</span>" +
      '<span class="collab-bar"><span class="collab-fill" style="width:' + (p.minutes / max * 100).toFixed(1) + "%;background:" + colorFor(p.name) + '"></span></span></span>' +
      '<span class="collab-time">' + fmtDur(p.minutes) + "</span>";
    row.title = "Click to filter the timeline by " + p.name;
    row.addEventListener("click", () => setParticipantFilter(p.name));
    box.appendChild(row);
  });
}

// ---- participant filter chip (analytics page) ------------------------------------------------
function setParticipantFilter(name) {
  state.participant = name;
  $("#participant-filter").value = name;
  updateChip();
  renderAnalyticsTimeline();
}
function clearParticipantFilter() {
  state.participant = "";
  $("#participant-filter").value = "";
  updateChip();
  renderAnalyticsTimeline();
}
function updateChip() {
  const chip = $("#filter-chip");
  if (state.participant) {
    chip.textContent = state.participant + "  ×";
    chip.classList.remove("hidden");
  } else {
    chip.classList.add("hidden");
  }
}

// ---- page 3: semantic search --------------------------------------------------------------------------------
// Idle: only the bar exists, so it sits centered on the page. Once results render,
// bar + results form one group that stays vertically centered — the bar rides at
// its top (see #view-search.active in style.css).
let searchTimer = null;
function onSearchInput() {
  clearTimeout(searchTimer);
  const q = $("#search-q").value.trim();
  $("#search-hint").style.display = q ? "none" : "";
  searchTimer = setTimeout(() => {
    if (!q) { $("#search-results").innerHTML = ""; return; }
    fetch("/api/search?q=" + encodeURIComponent(q))
      .then((r) => r.json())
      .then(renderSearch)
      .catch(() => {});
  }, 300);
}
function scoreClass(s) { return s >= 0.6 ? "score-high" : s >= 0.35 ? "score-mid" : "score-low"; }
function renderSearch(results) {
  $("#search-hint").style.display = "none";
  const box = $("#search-results");
  box.innerHTML = "";
  if (!results.length) {
    box.innerHTML = '<div class="empty">No matches — items may still be embedding (worker runs every 30s).</div>';
    return;
  }
  // Column header so every value has its own labeled column.
  const head = document.createElement("div");
  head.className = "search-head";
  head.innerHTML = "<span>Score</span><span>Kind</span><span>Content</span><span>When</span><span>Detail</span>";
  box.appendChild(head);
  for (const r of results) {
    let kindLabel, kindColor, content, when, detail, onClick;
    if (r.kind === "todo" && r.todo) {
      const t = r.todo;
      kindLabel = "Todo";
      kindColor = "var(--accent)";
      content = t.content;
      when = fmtDateTime(t.created_at);
      detail = t.completed_at ? "done " + fmtDateTime(t.completed_at) : "open";
      onClick = () => showView("todo");
    } else if (r.kind === "note" && r.note) {
      const n = r.note;
      kindLabel = "Note";
      kindColor = "#b07ce8";
      content = n.content;
      when = fmtDateTime(n.created_at);
      detail = n.updated_at ? "edited" : "—";
      onClick = () => highlightNote(r.note.id);
    } else {
      const a = r.activity;
      kindLabel = escapeHtml(a.category);
      kindColor = colorFor(a.category);
      content = a.description || "(no description)";
      when = new Date(a.start_time).toLocaleString(undefined, { month: "short", day: "numeric", hour: "2-digit", minute: "2-digit" });
      detail = a.participants.length ? escapeHtml(a.participants.join(", ")) : "—";
      onClick = () => openEditor(a);
    }
    const row = document.createElement("div");
    row.className = "search-row";
    // Reuse the existing cell-cat class so no CSS changes are needed.
    row.innerHTML =
      '<span class="score-pill ' + scoreClass(r.score) + '">' + r.score.toFixed(2) + "</span>" +
      '<span class="cell-cat"><span class="dot" style="background:' + kindColor + '"></span>' + kindLabel + "</span>" +
      '<span class="cell-desc">' + escapeHtml(content) + "</span>" +
      '<span class="cell-when">' + when + "</span>" +
      '<span class="cell-with">' + detail + "</span>";
    row.addEventListener("click", onClick);
    box.appendChild(row);
  }
}

// ---- spec §6.5: independent activity editor ----------------------------------------------------------------
function toLocalInput(iso) {
  if (!iso) return "";
  const d = new Date(iso);
  return d.getFullYear() + "-" + pad(d.getMonth() + 1) + "-" + pad(d.getDate()) + "T" + pad(d.getHours()) + ":" + pad(d.getMinutes());
}
function openEditor(a) {
  state.editing = a;
  $("#editor-title").textContent = "Edit activity #" + a.id;
  const sel = $("#ed-category");
  sel.innerHTML = "";
  const cats = state.categories.includes(a.category)
    ? state.categories
    : [a.category, ...state.categories]; // always offer the activity's own category
  for (const c of cats) {
    const o = document.createElement("option");
    o.value = c; o.textContent = c;
    sel.appendChild(o);
  }
  sel.value = a.category;
  $("#ed-participants").value = a.participants.join(", ");
  $("#ed-description").value = a.description || "";
  $("#ed-start").value = toLocalInput(a.start_time);
  $("#ed-end").value = toLocalInput(a.end_time);
  $("#ed-error").textContent = "";
  $("#editor").classList.remove("hidden");
}
function closeEditor() {
  $("#editor").classList.add("hidden");
  state.editing = null;
}
async function saveEditor() {
  const a = state.editing;
  if (!a) return;
  const body = {
    category: $("#ed-category").value,
    participants: $("#ed-participants").value.trim(),
    description: $("#ed-description").value,
    start_time: $("#ed-start").value ? new Date($("#ed-start").value).toISOString() : null,
    end_time: $("#ed-end").value ? new Date($("#ed-end").value).toISOString() : null,
  };
  const r = await fetch("/api/activities/" + a.id, {
    method: "PUT",
    headers: { "content-type": "application/json" },
    body: JSON.stringify(body),
  });
  if (r.status === 204) {
    closeEditor();
    // Refresh whatever page is showing.
    if (state.view === "dashboard") loadDashboard();
    else if (state.view === "analytics") loadAnalytics();
  } else {
    const msg = await r.text();
    $("#ed-error").textContent = "Error: " + msg;
  }
}

// ---- init ------------------------------------------------------------------------------------------------
function init() {
  setRange(daysAgo(6), new Date()); // analytics default: last 7 days
  renderAxis($("#axis"));
  renderAxis($("#dash-axis"));
  document.querySelectorAll(".tab").forEach((b) =>
    b.addEventListener("click", () => showView(b.dataset.view))
  );
  window.addEventListener("hashchange", () => {
    const v = location.hash.replace("#", "");
    if (VIEWS.includes(v) && v !== state.view) showView(v, false);
  });
  $("#from").addEventListener("change", (e) => { state.from = e.target.value; $("#range-note").textContent = formatRange(); loadAnalytics(); });
  $("#to").addEventListener("change", (e) => { state.to = e.target.value; $("#range-note").textContent = formatRange(); loadAnalytics(); });
  document.querySelectorAll("[data-range]").forEach((b) =>
    b.addEventListener("click", () => {
      const v = b.getAttribute("data-range");
      if (v === "7") setRange(daysAgo(6), new Date());
      else if (v === "30") setRange(daysAgo(29), new Date());
      else { const d = new Date(); setRange(new Date(d.getFullYear(), d.getMonth(), 1), d); }
      loadAnalytics();
    })
  );
  let pTimer;
  $("#participant-filter").addEventListener("input", (e) => {
    clearTimeout(pTimer);
    const val = e.target.value;
    pTimer = setTimeout(() => {
      state.participant = val.trim();
      updateChip();
      renderAnalyticsTimeline();
    }, 200);
  });
  $("#filter-chip").addEventListener("click", clearParticipantFilter);
  $("#search-q").addEventListener("input", onSearchInput);
  $("#todo-form").addEventListener("submit", onAddTodo);
  $("#note-form").addEventListener("submit", onAddNote);
  $("#notes-filter-input").addEventListener("input", onNotesFilterInput);
  $("#notes-filter-clear").addEventListener("click", clearNotesFilter);
  $("#nv-edit").addEventListener("click", editNoteFromViewer);
  $("#nv-close").addEventListener("click", closeNoteViewer);
  $("#note-viewer").addEventListener("click", (e) => {
    if (e.target.id === "note-viewer") closeNoteViewer();
  });
  document.addEventListener("keydown", (e) => {
    if (e.key === "Escape" && !$("#note-viewer").classList.contains("hidden")) closeNoteViewer();
  });
  $("#ed-save").addEventListener("click", saveEditor);
  $("#ed-cancel").addEventListener("click", closeEditor);
  $("#editor").addEventListener("click", (e) => { if (e.target.id === "editor") closeEditor(); });
  document.addEventListener("keydown", (e) => {
    if (e.key === "Escape" && !$("#editor").classList.contains("hidden")) closeEditor();
  });
  // Keep the dashboard's "now" panel and running durations fresh.
  setInterval(() => {
    if (state.view === "dashboard") loadDashboard();
  }, 60000);
  // Deep-linkable pages: #dashboard / #analytics / #search
  const initial = location.hash.replace("#", "");
  showView(VIEWS.includes(initial) ? initial : "dashboard", false);
}
document.addEventListener("DOMContentLoaded", init);
