"use strict";
// PAT dashboard — spec §6. Vanilla JS, no build step, served from the binary.
// Color palette + hash mirror the TUI theme (src/tui/mod.rs `mod theme`).
const $ = (s) => document.querySelector(s);

const PALETTE = ["#4f8ef7", "#f76e6e", "#5bc98c", "#e8b84d", "#b07ce8", "#4dc3e8", "#e87cb0", "#8ce84d"];
const DOW = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];

const state = {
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

// ---- data --------------------------------------------------------------------
async function loadAll() {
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
  renderStats();
  renderTimeline();
  renderBreakdown(stats);
  renderCollab(collab);
}

// ---- summary stat cards --------------------------------------------------------
function renderStats() {
  const box = $("#stats-cards");
  const stats = state.stats || { total_minutes: 0, by_category: [] };
  const days = new Set(state.activities.map((a) => ymd(new Date(a.start_time)))).size;
  const dayCount = Math.max(1, Math.round((new Date(state.to) - new Date(state.from)) / 86400000) + 1);
  const cards = [
    { value: fmtDur(stats.total_minutes), label: "total time", accent: "#4f8ef7" },
    { value: days + " / " + dayCount, label: "active days", accent: "#5bc98c" },
    { value: state.activities.length, label: "activities", accent: "#b07ce8" },
    { value: stats.by_category.length, label: "categories", accent: "#e8b84d" },
  ];
  box.innerHTML = cards.map((c) =>
    '<div class="stat-card" style="--card-accent:' + c.accent + '">' +
    '<div class="stat-value">' + escapeHtml(String(c.value)) + "</div>" +
    '<div class="stat-label">' + c.label + "</div></div>"
  ).join("");
}

// ---- hour axis ------------------------------------------------------------------
function renderAxis() {
  const axis = $("#axis");
  axis.innerHTML = '<div class="axis-spacer"></div><div class="axis-ticks"></div>';
  const ticks = axis.querySelector(".axis-ticks");
  for (let h = 0; h <= 24; h += 3) {
    const t = document.createElement("span");
    t.style.left = (h / 24 * 100) + "%";
    t.textContent = h === 24 ? "24" : pad(h);
    ticks.appendChild(t);
  }
}

// ---- spec §6.1: daily timeline ---------------------------------------------------
function renderTimeline() {
  const box = $("#timeline");
  box.innerHTML = "";
  const from = new Date(state.from + "T00:00:00"), to = new Date(state.to + "T00:00:00");
  const byDay = {};
  for (const a of state.activities) {
    const day = ymd(new Date(a.start_time));
    (byDay[day] = byDay[day] || []).push(a);
  }
  for (let d = new Date(from); d <= to; d.setDate(d.getDate() + 1)) {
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
      if (state.participant) {
        if (a.participants.includes(state.participant)) block.classList.add("highlight");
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

// ---- participant filter chip ---------------------------------------------------------------
function setParticipantFilter(name) {
  state.participant = name;
  $("#participant-filter").value = name;
  updateChip();
  renderTimeline();
}
function clearParticipantFilter() {
  state.participant = "";
  $("#participant-filter").value = "";
  updateChip();
  renderTimeline();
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

// ---- spec §6.4: semantic search --------------------------------------------------------------------------------
let searchTimer = null;
function onSearchInput() {
  clearTimeout(searchTimer);
  searchTimer = setTimeout(() => {
    const q = $("#search-q").value.trim();
    if (!q) { $("#search-results").innerHTML = ""; return; }
    fetch("/api/search?q=" + encodeURIComponent(q))
      .then((r) => r.json())
      .then(renderSearch)
      .catch(() => {});
  }, 300);
}
function scoreClass(s) { return s >= 0.6 ? "score-high" : s >= 0.35 ? "score-mid" : "score-low"; }
function renderSearch(results) {
  const box = $("#search-results");
  box.innerHTML = "";
  if (!results.length) {
    box.innerHTML = '<div class="empty">No matches — descriptions may still be embedding (worker runs every 30s).</div>';
    return;
  }
  // Column header so every value has its own labeled column.
  const head = document.createElement("div");
  head.className = "search-head";
  head.innerHTML = "<span>Score</span><span>Category</span><span>Description</span><span>When</span><span>With</span>";
  box.appendChild(head);
  for (const r of results) {
    const a = r.activity;
    const row = document.createElement("div");
    row.className = "search-row";
    row.innerHTML =
      '<span class="score-pill ' + scoreClass(r.score) + '">' + r.score.toFixed(2) + "</span>" +
      '<span class="cell-cat"><span class="dot" style="background:' + colorFor(a.category) + '"></span>' + escapeHtml(a.category) + "</span>" +
      '<span class="cell-desc">' + escapeHtml(a.description || "(no description)") + "</span>" +
      '<span class="cell-when">' + new Date(a.start_time).toLocaleString(undefined, { month: "short", day: "numeric", hour: "2-digit", minute: "2-digit" }) + "</span>" +
      '<span class="cell-with">' + (a.participants.length ? escapeHtml(a.participants.join(", ")) : "—") + "</span>";
    row.title = "Click to edit this activity";
    row.addEventListener("click", () => openEditor(a));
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
  for (const c of state.categories) {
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
    loadAll();
  } else {
    const msg = await r.text();
    $("#ed-error").textContent = "Error: " + msg;
  }
}

// ---- init ------------------------------------------------------------------------------------------------
function init() {
  setRange(daysAgo(6), new Date()); // spec §6.1 default: last 7 days
  renderAxis();
  $("#from").addEventListener("change", (e) => { state.from = e.target.value; $("#range-note").textContent = formatRange(); loadAll(); });
  $("#to").addEventListener("change", (e) => { state.to = e.target.value; $("#range-note").textContent = formatRange(); loadAll(); });
  document.querySelectorAll("[data-range]").forEach((b) =>
    b.addEventListener("click", () => {
      const v = b.getAttribute("data-range");
      if (v === "7") setRange(daysAgo(6), new Date());
      else if (v === "30") setRange(daysAgo(29), new Date());
      else { const d = new Date(); setRange(new Date(d.getFullYear(), d.getMonth(), 1), d); }
      loadAll();
    })
  );
  let pTimer;
  $("#participant-filter").addEventListener("input", (e) => {
    clearTimeout(pTimer);
    const val = e.target.value;
    pTimer = setTimeout(() => {
      state.participant = val.trim();
      updateChip();
      renderTimeline();
    }, 200);
  });
  $("#filter-chip").addEventListener("click", clearParticipantFilter);
  $("#search-q").addEventListener("input", onSearchInput);
  $("#ed-save").addEventListener("click", saveEditor);
  $("#ed-cancel").addEventListener("click", closeEditor);
  $("#editor").addEventListener("click", (e) => { if (e.target.id === "editor") closeEditor(); });
  document.addEventListener("keydown", (e) => {
    if (e.key === "Escape" && !$("#editor").classList.contains("hidden")) closeEditor();
  });
  loadAll();
}
document.addEventListener("DOMContentLoaded", init);
