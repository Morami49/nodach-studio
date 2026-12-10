// CODE-kinds (BQ-kinds-on-record): the Kinds planet's editor and node cards, as a code node run sealed by K1.
// Define a kind (fields with a data class each, statuses, declared actions), make nodes of it, and take its actions.
// Every write is proposed: the person confirms it, and the hub checks it again (kinds.rs).
const TYPES = ["text", "number", "money", "percent", "date", "choice", "link", "timing"];
const CLASSES = [["public", "Public"], ["nodach_work", "Nodach's own work"], ["business", "Business"], ["personal", "Personal"], ["special", "Special category"]];
const OPS = [["set_status", "Change status"], ["set_field", "Set a field"]];
const SWITCHES = ["add_nodes", "comment", "link_move", "money", "legal", "change_rules", "run_agents"];
const TIMINGS = [["dated", "On a date"], ["relative", "Days after an event"], ["after_previous", "After the previous stage"], ["recurring", "Recurring"], ["open", "Open / unknown"]];
let view = {tab: "kinds", kind: null, nf: 2, na: 1}, vals = {}, said = "", kinds = [], nodes = [];

const e = s => String(s == null ? "" : s).replace(/[&<>"]/g, c => ({"&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;"}[c]));
const v = id => vals[id] == null ? "" : vals[id];
const inp = (id, ph, type, w) => `<input id="${id}" type="${type || "text"}" placeholder="${e(ph || "")}" value="${e(v(id))}" style="width:${w || "auto"};max-width:100%">`;
const sel = (id, opts) => `<select id="${id}" style="max-width:120px">${opts.map(o => { const [k, l] = Array.isArray(o) ? o : [o, o]; return `<option value="${e(k)}"${v(id) === k ? " selected" : ""}>${e(l)}</option>`; }).join("")}</select>`;
const cls = c => (CLASSES.find(x => x[0] === c) || [c, c])[1];
const money = m => m && m.amount != null ? `${e(m.currency)} ${(m.amount / 100).toFixed(2)}` : "";
const when = t => !t ? "" : t.kind === "dated" ? `on ${e(t.date)}` : t.kind === "relative" ? `${e(t.days)} days after ${e(t.event)}` : t.kind === "recurring" ? `every ${e(t.every)}` : t.kind === "after_previous" ? "after the previous stage" : "open";
const show = (f, x) => x == null || x === "" ? `<span style="opacity:.5">—</span>` : f.type === "money" ? money(x) : f.type === "timing" ? when(x) : e(typeof x === "object" ? JSON.stringify(x) : x);

async function load() {
  const all = await nodach.read({});
  kinds = all.filter(n => n.type === "kind" && n.kind);
  nodes = all.filter(n => n.kind_of);
}

function kindsHtml() {
  if (!kinds.length) return `<p>No kinds yet. A kind is a new sort of node: its fields, each with a data class, and the actions people can take on it.</p>`;
  return kinds.map(k => { const d = k.kind, mine = nodes.filter(n => n.kind_of === k.id);
    return `<div class="kind" style="border:1px solid #8884;border-radius:8px;padding:8px;margin:6px 0">
      <b>${e(d.label || d.name)}</b> <small style="opacity:.7">${e(k.id)} · ${mine.length} node${mine.length === 1 ? "" : "s"}</small>
      <table style="width:100%;font-size:12px;margin-top:4px"><thead><tr><th align="left">Field</th><th align="left">Type</th><th align="left">Data class</th></tr></thead><tbody>
      ${(d.fields || []).map(f => `<tr><td>${e(f.label || f.key)}${f.required ? " *" : ""}</td><td>${e(f.type)}</td><td>${e(cls(f.data_class))}</td></tr>`).join("")}</tbody></table>
      <p style="font-size:12px;margin:4px 0">Statuses: ${e((d.statuses || ["open", "done", "closed"]).join(" → "))}. Actions: ${(d.actions || []).map(a => `${e(a.label || a.id)} <small>(needs ${e(String(a.needs).replace(/_/g, " "))}, ${e(a.risk || "low")} risk)</small>`).join(", ") || "none"}</p>
      <button data-act="open" data-value="${e(k.id)}">Open its nodes</button></div>`; }).join("");
}

function fieldInput(f, p) {
  const id = p + f.key;
  if (f.type === "money") return `${inp(id + "__amt", "amount, e.g. 500.00", "number")} ${sel(id + "__cur", ["GBP", "EUR", "USD"])}`;
  if (f.type === "choice") return sel(id, [["", "—"], ...(f.options || [])]);
  if (f.type === "timing") return `${sel(id + "__kind", [["", "—"], ...TIMINGS])} ${inp(id + "__date", "date", "date")} ${inp(id + "__event", "event, e.g. start date")} ${inp(id + "__days", "days", "number")} ${inp(id + "__every", "every, e.g. month")}`;
  return inp(id, f.type === "link" ? "node id" : f.label || f.key, f.type === "number" || f.type === "percent" ? "number" : f.type === "date" ? "date" : "text");
}
function fieldValue(f, p, fs) {
  const id = p + f.key;
  if (f.type === "money") return fs[id + "__amt"] === "" ? undefined : {amount: Math.round(parseFloat(fs[id + "__amt"]) * 100), currency: fs[id + "__cur"]};
  if (f.type === "timing") { const k = fs[id + "__kind"]; if (!k) return undefined;
    return k === "dated" ? {kind: k, date: fs[id + "__date"]} : k === "relative" ? {kind: k, event: fs[id + "__event"], days: parseInt(fs[id + "__days"] || "0", 10)} : k === "recurring" ? {kind: k, every: fs[id + "__every"]} : {kind: k}; }
  const x = fs[id]; if (x === "" || x == null) return undefined;
  return f.type === "number" || f.type === "percent" ? Number(x) : x;
}

function nodesHtml() {
  const k = kinds.find(x => x.id === view.kind); if (!k) return "";
  const d = k.kind, mine = nodes.filter(n => n.kind_of === k.id);
  return `<p><button data-act="tab" data-value="kinds">← Kinds</button> <b>${e(d.label || d.name)}</b></p>
    ${mine.map(n => `<div class="node" style="border:1px solid #8884;border-radius:8px;padding:8px;margin:6px 0"><b>${e(n.title || n.id)}</b> <small>${e(n.id)} · ${e(n.status)}</small>
      <table style="font-size:12px">${(d.fields || []).map(f => `<tr><td style="opacity:.7;padding-right:8px">${e(f.label || f.key)}</td><td>${show(f, n.fields[f.key])}</td></tr>`).join("")}</table>
      <div>${(n.actions || []).map(a => `${a.op === "set_field" ? inp("val_" + n.id + "_" + a.id, a.field || "value") : ""}<button data-act="do" data-value="${e(n.id + "|" + a.id)}"${a.ok ? "" : ` disabled title="${e(a.why)}"`}>${e(a.label)}${a.risk === "high" ? " ⚠" : ""}</button>${a.ok ? "" : ` <small style="opacity:.7">${e(a.why)}</small>`}`).join(" ")}</div></div>`).join("") || "<p>No nodes of this kind yet.</p>"}
    <h4>New ${e(d.label || d.name)}</h4>
    <p>${inp("nn_id", "id, e.g. PS-1")} ${inp("nn_title", "title")}</p>
    <table style="font-size:12px">${(d.fields || []).map(f => `<tr><td>${e(f.label || f.key)}${f.required ? " *" : ""}</td><td>${fieldInput(f, "nv_")}</td></tr>`).join("")}</table>
    <button data-act="mknode">Propose this node</button>`;
}

function newKindHtml() {
  const rows = [], acts = [];
  for (let i = 0; i < view.nf; i++) rows.push(`<tr><td>${inp(`f${i}_key`, "key, e.g. amount", "text", "100px")}</td><td>${sel(`f${i}_type`, TYPES)}</td><td>${sel(`f${i}_class`, [["", "data class…"], ...CLASSES])}</td><td><input id="f${i}_req" type="checkbox"${vals[`f${i}_req`] ? " checked" : ""}> req.</td><td>${inp(`f${i}_opts`, "choices, a, b", "text", "90px")}</td></tr>`);
  for (let i = 0; i < view.na; i++) acts.push(`<tr><td>${inp(`a${i}_id`, "id, e.g. mark_due", "text", "100px")}</td><td>${sel(`a${i}_op`, OPS)}</td><td>${inp(`a${i}_to`, "status or field", "text", "80px")}</td><td>${sel(`a${i}_needs`, SWITCHES)}</td><td>${sel(`a${i}_risk`, ["low", "high"])}</td></tr>`);
  return `<p><button data-act="tab" data-value="kinds">← Kinds</button> <b>New kind</b></p>
    <p>${inp("nk_name", "name, e.g. payment_stage")} ${inp("nk_label", "label, e.g. Payment stage")}</p>
    <p>${inp("nk_statuses", "statuses, e.g. planned, due, paid")}</p>
    <h4>Fields <small style="font-weight:normal">each one says what class of data it holds</small></h4>
    <table style="font-size:12px">${rows.join("")}</table><button data-act="addf">+ Field</button>
    <h4>Actions</h4><table style="font-size:12px">${acts.join("")}</table><button data-act="adda">+ Action</button>
    <p><button data-act="mkkind">Propose this kind</button></p>`;
}

function draw() {
  const body = view.tab === "new" ? newKindHtml() : view.tab === "nodes" ? nodesHtml() : `<p><button data-act="tab" data-value="new">+ New kind</button></p>${kindsHtml()}`;
  nodach.draw(`<div style="font:13px system-ui;max-width:640px"><h3 style="margin:2px 0 6px">Kinds</h3>${said ? `<p id="said" style="padding:4px 6px;border-radius:6px;background:#8882">${e(said)}</p>` : ""}${body}</div>`);
}
const keep = fs => { vals = Object.assign({}, vals, fs); };
const tell = (r, ok) => { said = r && r.ok ? ok : "Not written: " + ((r && r.why) || "refused"); };

nodach.on("tab", async (t, fs) => { keep(fs); view.tab = t; said = ""; await load(); draw(); });
nodach.on("open", async k => { view = Object.assign(view, {tab: "nodes", kind: k}); said = ""; await load(); draw(); });
nodach.on("addf", (_, fs) => { keep(fs); view.nf++; draw(); });
nodach.on("adda", (_, fs) => { keep(fs); view.na++; draw(); });
nodach.on("mkkind", async (_, fs) => {
  keep(fs);
  const name = String(fs.nk_name || "").trim(), fields = [], actions = [];
  for (let i = 0; i < view.nf; i++) { const key = String(fs[`f${i}_key`] || "").trim(); if (!key) continue;
    const f = {key, type: fs[`f${i}_type`], data_class: fs[`f${i}_class`], required: !!fs[`f${i}_req`]};
    if (f.type === "choice") f.options = String(fs[`f${i}_opts`] || "").split(",").map(x => x.trim()).filter(Boolean);
    if (!f.data_class) { said = `Field ${key} needs a data class.`; return draw(); }
    fields.push(f); }
  for (let i = 0; i < view.na; i++) { const id = String(fs[`a${i}_id`] || "").trim(); if (!id) continue;
    const op = fs[`a${i}_op`], to = String(fs[`a${i}_to`] || "").trim();
    actions.push({id, needs: fs[`a${i}_needs`], risk: fs[`a${i}_risk`], does: op === "set_status" ? {op, status: to} : {op, field: to}}); }
  const statuses = String(fs.nk_statuses || "").split(",").map(x => x.trim()).filter(Boolean);
  const kind = {name, label: String(fs.nk_label || "").trim() || name, fields, actions};
  if (statuses.length) kind.statuses = statuses;
  const r = await nodach.propose({kind: "item.create", body: {id: "KIND-" + name, type: "kind", title: kind.label, meta: {kind}}});
  tell(r, `Kind ${kind.label} written.`);
  if (r && r.ok) { vals = {}; view = {tab: "kinds", kind: null, nf: 2, na: 1}; await load(); }
  draw();
});
nodach.on("mknode", async (_, fs) => {
  keep(fs);
  const k = kinds.find(x => x.id === view.kind), fields = {};
  for (const f of k.kind.fields || []) { const x = fieldValue(f, "nv_", fs); if (x !== undefined) fields[f.key] = x; }
  const r = await nodach.propose({kind: "item.create", body: {id: String(fs.nn_id || "").trim(), type: k.kind.name, title: fs.nn_title, meta: {fields}}});
  tell(r, "Node written.");
  if (r && r.ok) { vals = {}; await load(); }
  draw();
});
nodach.on("do", async (x, fs) => {
  keep(fs);
  const [node, action] = String(x).split("|");
  const r = await nodach.propose({kind: "act", item: node, body: {action, value: fs["val_" + node + "_" + action]}});
  tell(r, "Done.");
  await load(); draw();
});
nodach.ready(async () => { await load(); draw(); });
