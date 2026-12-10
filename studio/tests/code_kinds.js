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
      <button data-act="open" data-value="${e(k.id)}">Open its nodes</button> <button data-act="edit" data-value="${e(k.id)}">Edit kind</button></div>`; }).join("");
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

const lab = (text, html) => `<label style="display:inline-block;margin:0 8px 6px 0;vertical-align:top"><small style="display:block;opacity:.75">${text}</small>${html}</label>`;
const box = html => `<div style="border:1px solid #8884;border-radius:8px;padding:6px 8px;margin:6px 0">${html}</div>`;
function newKindHtml() {
  const rows = [], acts = [], editing = view.edit;
  for (let i = 0; i < view.nf; i++) rows.push(box(
    lab("Key (the field's name)", inp(`f${i}_key`, "e.g. amount", "text", "130px")) + lab("Type", sel(`f${i}_type`, TYPES))
    + lab("Data class: how sensitive", sel(`f${i}_class`, [["", "choose…"], ...CLASSES]))
    + lab("Required", `<input id="f${i}_req" type="checkbox"${vals[`f${i}_req`] ? " checked" : ""}>`)
    + lab("Choices (type choice only)", inp(`f${i}_opts`, "e.g. approval, auto", "text", "150px"))));
  for (let i = 0; i < view.na; i++) acts.push(box(
    lab("Button id", inp(`a${i}_id`, "e.g. mark_due", "text", "120px")) + lab("What it does", sel(`a${i}_op`, OPS))
    + lab("To (a status, or a field)", inp(`a${i}_to`, "e.g. due", "text", "110px"))
    + lab("Who can press it (switch needed)", sel(`a${i}_needs`, SWITCHES)) + lab("Risk (agents never press high)", sel(`a${i}_risk`, ["low", "high"]))));
  return `<p><button data-act="tab" data-value="kinds">← Kinds</button> <b>${editing ? "Edit " + e(editing) + " (saves a new version; old nodes keep theirs)" : "New kind"}</b></p>
    <p>${lab("Name (lowercase, _)", editing ? `<b>${e(v("nk_name"))}</b>` : inp("nk_name", "e.g. payment_stage", "text", "160px"))}${lab("Label people see", inp("nk_label", "e.g. Payment stage", "text", "160px"))}</p>
    <p>${lab("Statuses, in order", inp("nk_statuses", "e.g. planned, due, paid", "text", "240px"))}</p>
    <h4 style="margin:8px 0 2px">Fields <small style="font-weight:normal">what each node of this kind holds</small></h4>
    ${rows.join("")}<button data-act="addf">+ Field</button>
    <h4 style="margin:8px 0 2px">Actions <small style="font-weight:normal">buttons on each node; leave empty for none</small></h4>${acts.join("")}<button data-act="adda">+ Action</button>
    <p><button data-act="mkkind">${editing ? "Propose this version" : "Propose this kind"}</button></p>`;
}

function draw() {
  const body = view.tab === "new" ? newKindHtml() : view.tab === "nodes" ? nodesHtml() : `<p><button data-act="tab" data-value="new">+ New kind</button></p>${kindsHtml()}`;
  nodach.draw(`<div style="font:13px system-ui;max-width:640px"><h3 style="margin:2px 0 6px">Kinds</h3>${said ? `<p id="said" style="padding:4px 6px;border-radius:6px;background:#8882">${e(said)}</p>` : ""}${body}</div>`);
}
const keep = fs => { vals = Object.assign({}, vals, fs); };
const tell = (r, ok) => { said = r && r.ok ? ok : "Not written: " + ((r && r.why) || "refused"); };

nodach.on("tab", async (t, fs) => { keep(fs); if (t !== "new" || view.edit) { if (view.edit) vals = {}; view.edit = null; } view.tab = t; said = ""; await load(); draw(); });
nodach.on("open", async k => { view = Object.assign(view, {tab: "nodes", kind: k}); said = ""; await load(); draw(); });
// Edit: the form opens filled with the kind as it stands; proposing writes a new version (the hub keeps the old one)
nodach.on("edit", async id => {
  await load(); const k = kinds.find(x => x.id === id); if (!k) return;
  const d = k.kind, f = d.fields || [], a = d.actions || [];
  vals = {nk_name: d.name, nk_label: d.label || "", nk_statuses: (d.statuses || []).join(", ")};
  f.forEach((x, i) => Object.assign(vals, {[`f${i}_key`]: x.key, [`f${i}_type`]: x.type, [`f${i}_class`]: x.data_class, [`f${i}_req`]: !!x.required, [`f${i}_opts`]: (x.options || []).join(", ")}));
  a.forEach((x, i) => Object.assign(vals, {[`a${i}_id`]: x.id, [`a${i}_op`]: (x.does || {}).op, [`a${i}_to`]: (x.does || {}).status || (x.does || {}).field || "", [`a${i}_needs`]: x.needs, [`a${i}_risk`]: x.risk || "low"}));
  view = {tab: "new", kind: null, edit: id, nf: f.length + 1, na: a.length + 1}; said = ""; draw();
});
nodach.on("addf", (_, fs) => { keep(fs); view.nf++; draw(); });
nodach.on("adda", (_, fs) => { keep(fs); view.na++; draw(); });
nodach.on("mkkind", async (_, fs) => {
  keep(fs);
  const name = view.edit ? view.edit.slice(5) : String(fs.nk_name || "").trim(), fields = [], actions = [];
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
  const r = view.edit ? await nodach.propose({kind: "item.edit", item: view.edit, body: {meta: {kind}}})
    : await nodach.propose({kind: "item.create", body: {id: "KIND-" + name, type: "kind", title: kind.label, meta: {kind}}});
  tell(r, view.edit ? `New version of ${kind.label} written.` : `Kind ${kind.label} written.`);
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
