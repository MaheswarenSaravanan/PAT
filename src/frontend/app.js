"use strict";
// PAT dashboard — spec §6. Vanilla JS, no build step, served from the binary.
const $ = (s) => document.querySelector(s);

const PALETTE = ["#4f8ef7", "#f76e6e", "#5bc98c", "#e8b84d", "#b07ce8", "#4dc3e8", "#e87cb0", "#8ce84d"];

const state = { from: "", to: "", participant: "", activities: [], categories: [], editing: null };

function pad(n) { return String(n).padStart(2, "0"); }
function ymd(d) { return d.getFullYear() + "-" + pad(d.getMonth() + 1) + "-" + pad(d.getDate()); }
function daysAgo(n) { const d = new Date(); d.setDate(d.getDate() - n); return d; }
function setRange(fromD, toD) {
  state.from = ymd(fromD); state.to = ymd(toD);
  $("#from").value = state.from; $("#to").value = state.to;
}

function colorFor(cat) {
  let h = 0;
  for (const c of cat) h = (h * 31 + c.charCodeAt(0)) >>> 0;
  return PALETTE[h % PALETTE.length];
}
function minutesOf(iso) { const d = new Date(iso); return d.getHours() * 60 + d.getMinutes(); }
function fmtDur(mins) {
  const h = Math.floor(mins / 60), m = mins % 60;
  if (h && m) return h + "h " + m + "m";
  if (h) return h + "h";
  return m + "m";
}
function escapeHtml(s) {
  return String(s).replace(/[&<>"']/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" }[c]));
}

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
  renderTimeline();
  renderBreakdown(stats);
  renderCollab(collab);
}

// ---- spec §6.1: daily timeline -------------------------------------------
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
    row.className = "day-row";
    const label = document.createElement("div");
    label.className = "day-label";
    label.textContent = key;
    row.appendChild(label);
    const track = document.createElement("div");
    track.className = "day-track";
    for (const a of acts) {
      const block = document.createElement("div");
      block.className = "block";
      const startM = minutesOf(a.start_time);
      const endM = a.end_time ? minutesOf(a.end_time) : 1440; // open activity clamps to end of day
      block.style.left = (startM / 1440 * 100) + "%";
      block.style.width = Math.max((endM - startM) / 1440 * 100, 0.7) + "%";
      block.style.background = colorFor(a.category);
      if (!a.end_time) block.classList.add("active");
      block.title = a.category +
        (a.participants.length ? " · " + a.participants.join(", ") : "") +
        (a.description ? " — " + a.description : "");
      if (state.participant) {
        if (a.participants.includes(state.participant)) block.classList.add("highlight");
        else block.classList.add("dimmed");
      }
      block.addEventListener("click", () => openEditor(a));
      track.appendChild(block);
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

// ---- spec §6.2: breakdown --------------------------------------------------
function renderBreakdown(stats) {
  const box = $("#breakdown");
  box.innerHTML = "";
  const total = document.createElement("div");
  total.className = "total";
  total.textContent = "Total: " + fmtDur(stats.total_minutes);
  box.appendChild(total);
  if (!stats.by_category.length) {
    box.appendChild(Object.assign(document.createElement("div"), { className: "empty", textContent: "No completed activities in range" }));
    return;
  }
  const max = Math.max(1, ...stats.by_category.map((c) => c[1]));
  for (const [cat, mins] of stats.by_category) {
    const row = document.createElement("div");
    row.className = "bar-row";
    const lab = document.createElement("span");
    lab.className = "bar-label";
    lab.textContent = cat;
    const bar = document.createElement("div");
    bar.className = "bar";
    const fill = document.createElement("div");
    fill.className = "bar-fill";
    fill.style.width = (mins / max * 100) + "%";
    fill.style.background = colorFor(cat);
    bar.appendChild(fill);
    const val = document.createElement("span");
    val.className = "bar-val";
    val.textContent = fmtDur(mins);
    row.appendChild(lab); row.appendChild(bar); row.appendChild(val);
    box.appendChild(row);
  }
}

// ---- spec §6.3: collaborators ----------------------------------------------
function renderCollab(list) {
  const box = $("#collaborators");
  box.innerHTML = "";
  if (!list.length) {
    box.innerHTML = '<div class="empty">No participants yet</div>';
    return;
  }
  for (const p of list) {
    const row = document.createElement("div");
    row.className = "collab-row";
    row.innerHTML = "<span>" + escapeHtml(p.name) + "</span><span>" + fmtDur(p.minutes) + "</span>";
    // click-to-filter (spec §6.3)
    row.addEventListener("click", () => {
      $("#participant-filter").value = p.name;
      state.participant = p.name;
      renderTimeline();
    });
    box.appendChild(row);
  }
}

// ---- spec §6.4: semantic search ---------------------------------------------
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
function renderSearch(results) {
  const box = $("#search-results");
  box.innerHTML = "";
  if (!results.length) {
    box.innerHTML = '<div class="empty">No matches (descriptions may still be embedding)</div>';
    return;
  }
  for (const r of results) {
    const a = r.activity;
    const row = document.createElement("div");
    row.className = "search-row";
    const score = document.createElement("span");
    score.className = "score";
    score.textContent = r.score.toFixed(2);
    const txt = document.createElement("span");
    txt.textContent = a.category + " · " + (a.description || "(no description)") + " · " + new Date(a.start_time).toLocaleString();
    row.appendChild(score); row.appendChild(txt);
    row.addEventListener("click", () => openEditor(a));
    box.appendChild(row);
  }
}

// ---- spec §6.5: independent activity editor ----------------------------------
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

// ---- init ---------------------------------------------------------------------
function init() {
  setRange(daysAgo(6), new Date()); // spec §6.1 default: last 7 days
  $("#from").addEventListener("change", (e) => { state.from = e.target.value; loadAll(); });
  $("#to").addEventListener("change", (e) => { state.to = e.target.value; loadAll(); });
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
    pTimer = setTimeout(() => { state.participant = val.trim(); renderTimeline(); }, 200);
  });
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
