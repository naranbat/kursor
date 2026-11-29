"use strict";

const sections = {
  keymap: ["Keybindings", "Use physical key names such as F8, CtrlLeft+J, or ShiftLeft double tap. Separate alternatives with commas. An empty value unbinds a command."],
  behavior: ["Behavior", "Tune timing, cursor movement, and free mode."],
  grids: ["Grids", "Edit the selection layers and nudge resolution. To add or remove a grid, use the YAML tab."],
  monitors: ["Monitors", "Use automatic orientation, the first grid for all displays, or custom monitor mappings defined in the YAML tab."],
  style: ["Appearance", "Change colors, opacity, font, and grid lines."],
  yaml: ["YAML", "Edit or import the full file. Kursor validates it before replacing your current settings."],
};

const choices = {
  "behavior.action_level": [[1, "Level 1"], [2, "Level 2"], ["subgrid", "Sub-grid"]],
  "behavior.cursor_park": ["left", "right", "top", "bottom", "top_left", "top_right", "bottom_left", "bottom_right"],
  "monitors.mode": ["auto", "single", "custom"],
  "style.grid_lines": ["lines", "dots", "none"],
};

const byId = id => document.getElementById(id);
const search = byId("search");
const yaml = byId("yaml");
const file = byId("file");
const apply = byId("apply");
const staged = new Map();
let data;
let section = "keymap";
let yamlChanged = false;
let saving = false;
let readFile;

for (const [key, [title]] of Object.entries(sections)) {
  const button = document.createElement("button");
  button.type = "button";
  button.dataset.section = key;
  button.textContent = title;
  button.addEventListener("click", () => navigate(key));
  byId("sections").append(button);
}

function message(text, isError = false) {
  const status = byId("status");
  status.textContent = text;
  status.classList.toggle("error", isError);
}

function dirty() {
  return yamlChanged || staged.size > 0;
}

function refreshButton() {
  apply.disabled = saving || !dirty();
}

function navigate(key) {
  if (key !== section && (key === "yaml" || section === "yaml") && dirty()) {
    message("Apply your changes or reload from disk before switching between fields and the YAML tab.", true);
    return;
  }
  section = key;
  search.value = "";
  render();
}

function valueAt(tree, path) {
  return path.reduce((value, key) => {
    return value && typeof value === "object" && Object.hasOwn(value, key) ? value[key] : undefined;
  }, tree);
}

function leaves(current, defaults, path) {
  const value = current ?? defaults;
  if (Array.isArray(value)) {
    return value.flatMap((item, index) => {
      const matchingDefault = Array.isArray(defaults) && item?.name
        ? defaults.find(grid => grid.name === item.name)
        : defaults?.[index];
      return leaves(item, matchingDefault, [...path, index]);
    });
  }
  if (value && typeof value === "object") {
    const keys = new Set([...Object.keys(defaults ?? {}), ...Object.keys(value)]);
    return [...keys].flatMap(key => leaves(valueAt(current, [key]), valueAt(defaults, [key]), [...path, key]));
  }
  if (["boolean", "string", "number"].includes(typeof value)) {
    return [{path, value, fallback: defaults}];
  }
  return [];
}

function pretty(key) {
  return typeof key === "number" ? `Grid ${key + 1}` : key.replaceAll("_", " ");
}

function render() {
  if (!data) return;
  const query = search.value.trim().toLowerCase();
  const isYaml = section === "yaml" && !query;
  for (const button of byId("sections").children) {
    if (button.dataset.section === section && !query) button.setAttribute("aria-current", "page");
    else button.removeAttribute("aria-current");
  }
  byId("section-title").textContent = query ? "Search results" : sections[section][0];
  byId("description").textContent = query ? "" : sections[section][1];
  for (const id of ["yaml", "yaml-label", "import", "export"]) byId(id).hidden = !isYaml;
  for (const id of ["preset-save", "preset-load"]) byId(id).hidden = isYaml || Boolean(query);
  const fields = byId("fields");
  fields.replaceChildren();
  if (isYaml) return;
  const keys = query ? Object.keys(sections).filter(key => key !== "yaml") : [section];
  let matches = 0;
  for (const key of keys) {
    const entries = leaves(valueAt(data.current, [key]), valueAt(data.defaults, [key]), [key])
      .filter(field => {
        const words = [...field.path.map(pretty), sections[key][0], String(field.value)].join(" ").toLowerCase();
        return query.split(/\s+/).every(word => words.includes(word));
      });
    if (!entries.length) continue;
    matches += entries.length;
    const group = document.createElement("fieldset");
    const title = document.createElement("legend");
    title.textContent = sections[key][0];
    group.append(title);
    for (const field of entries) group.append(row(field));
    fields.append(group);
  }
  if (!matches) fields.textContent = query ? "No settings match your search." : "No fields are defined for this section.";
}

function row(field) {
  const name = field.path.slice(1).map(pretty).join(" / ");
  const label = document.createElement("label");
  const id = `field-${field.path.join("-")}`;
  label.htmlFor = id;
  label.textContent = name;
  const options = choices[field.path.join(".")];
  const input = document.createElement(options ? "select" : "input");
  input.id = id;
  if (options) {
    for (const option of options) {
      const [value, title] = Array.isArray(option) ? option : [option, pretty(option)];
      input.add(new Option(title, JSON.stringify(value)));
    }
  } else if (typeof field.value === "boolean") {
    input.type = "checkbox";
  } else if (typeof field.value === "number") {
    input.type = "number";
    input.step = "any";
  }
  const path = JSON.stringify(field.path);
  const showValue = value => {
    if (options) input.value = JSON.stringify(value);
    else if (input.type === "checkbox") input.checked = value;
    else input.value = value;
  };
  showValue(staged.get(path)?.value ?? field.value);
  const reset = document.createElement("button");
  reset.type = "button";
  reset.textContent = "Reset";
  reset.setAttribute("aria-label", `Reset ${name}`);
  const stage = (value, valid) => {
    if (valid && value === field.value) staged.delete(path);
    else staged.set(path, {path: field.path, value, valid});
    message(dirty() ? "Changes are ready to apply." : "");
    refreshButton();
  };
  reset.disabled = field.fallback === undefined;
  reset.addEventListener("click", () => {
    showValue(field.fallback);
    stage(field.fallback, true);
  });
  input.addEventListener("input", () => {
    if (options) stage(JSON.parse(input.value), true);
    else if (input.type === "checkbox") stage(input.checked, true);
    else if (input.type === "number") stage(input.valueAsNumber, Number.isFinite(input.valueAsNumber));
    else stage(input.value, true);
  });
  const row = document.createElement("div");
  row.className = "field";
  row.append(label, input, reset);
  return row;
}

async function request(route, body) {
  const response = await fetch(route, body === undefined ? {} : {
    method: "POST",
    headers: {"Content-Type": "application/json"},
    body: JSON.stringify(body),
  });
  if (!response.ok) throw new Error(await response.text());
  return response.json();
}

function install(next) {
  data = next;
  byId("path").textContent = data.path;
  staged.clear();
  yamlChanged = false;
  yaml.value = data.yaml;
  if (data.current === null) section = "yaml";
  message(data.warning ? `Kursor is using defaults: ${data.warning}` : "", Boolean(data.warning));
  render();
  refreshButton();
}

async function save() {
  if (!data || apply.disabled) return;
  const changes = [...staged.values()];
  if (changes.some(change => !change.valid)) {
    message("Enter a number in each edited numeric field before applying.", true);
    return;
  }
  const body = yamlChanged ? {yaml: yaml.value} : {fields: changes.map(({path, value}) => ({path, value}))};
  saving = true;
  refreshButton();
  try {
    const next = await request("save", {revision: data.revision, ...body});
    install(next);
    message("Saved. A running Kursor instance picks up the changes automatically.");
  } catch (error) {
    message(error.message, true);
  } finally {
    saving = false;
    refreshButton();
  }
}

function download(name, contents, contentType) {
  const url = URL.createObjectURL(new Blob([contents], {type: contentType}));
  const link = document.createElement("a");
  link.href = url;
  link.download = name;
  link.click();
  window.setTimeout(() => URL.revokeObjectURL(url), 1000);
}

function choose(accept, read) {
  file.value = "";
  file.accept = accept;
  readFile = read;
  file.click();
}

function requireData() {
  if (!data) throw new Error("The configuration has not loaded.");
}

file.addEventListener("change", async () => {
  try {
    const picked = file.files[0];
    if (picked) {
      if (picked.size > 256 * 1024) throw new Error("The selected file exceeds 256 KiB.");
      readFile(await picked.text());
    }
  } catch (error) {
    message(error.message, true);
  }
});

search.addEventListener("input", () => {
  if (yamlChanged) {
    search.value = "";
    message("Apply your YAML changes or reload before searching fields.", true);
  }
  render();
});
yaml.addEventListener("input", () => {
  yamlChanged = yaml.value !== data.yaml;
  refreshButton();
});

byId("apply").addEventListener("click", save);
byId("reload").addEventListener("click", async () => {
  if (dirty() && !window.confirm("Discard changes that have not been applied?")) return;
  try { install(await request("state")); }
  catch (error) { message(error.message, true); }
});
byId("export").addEventListener("click", () => {
  if (data) download("kursor-config.yaml", yaml.value, "application/yaml");
});
byId("import").addEventListener("click", () => choose(".yaml,.yml", contents => {
  requireData();
  yaml.value = contents;
  yamlChanged = contents !== data.yaml;
  message("YAML imported into the editor. Apply changes to validate and save it.");
  refreshButton();
}));
byId("preset-save").addEventListener("click", () => {
  if (!data) return;
  const fields = leaves(valueAt(data.current, [section]), valueAt(data.defaults, [section]), [section])
    .map(({path, value}) => ({path, value: staged.get(JSON.stringify(path))?.value ?? value}));
  download(`kursor-${section}-preset.json`, JSON.stringify({section, fields}, null, 2), "application/json");
});
byId("preset-load").addEventListener("click", () => {
  const expectedSection = section;
  choose(".json", contents => {
    requireData();
    const preset = JSON.parse(contents);
    if (preset.section !== expectedSection || section !== expectedSection || !Array.isArray(preset.fields)) {
      throw new Error("This preset is for a different settings section.");
    }
    const available = new Map(leaves(valueAt(data.current, [section]), valueAt(data.defaults, [section]), [section])
      .map(field => [JSON.stringify(field.path), field.value]));
    const validated = preset.fields.map(({path, value}) => {
      const key = JSON.stringify(path);
      const allowed = choices[path.join(".")];
      const valid = allowed ? allowed.some(option => (Array.isArray(option) ? option[0] : option) === value)
        : typeof available.get(key) === typeof value && ["string", "number", "boolean"].includes(typeof value);
      if (!available.has(key) || !valid) throw new Error("This preset contains an unknown field or value.");
      return [key, {path, value, valid: true}];
    });
    for (const [key, field] of validated) staged.set(key, field);
    message("Preset loaded. Apply changes to validate and save it.");
    render();
    refreshButton();
  });
});
document.addEventListener("keydown", event => {
  if ((event.ctrlKey || event.metaKey) && event.key.toLowerCase() === "s") {
    event.preventDefault();
    save();
  }
});

request("state").then(install).catch(error => message(error.message, true));
window.setInterval(() => fetch("alive").catch(() => {}), 60_000);
