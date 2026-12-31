// What a widget can import from "driftglass". It only makes descriptions: of what the
// widget needs, and of what it shows. Driftglass checks both, and does the work.

// The time is something to ask for, with `clock`.
{
  const Real = Date;
  const noTime = () => { throw new TypeError("Use clock() in needs to get the time"); };
  globalThis.Date = new Proxy(Real, {
    apply: noTime,
    construct: (_, values, target) => (values.length ? Reflect.construct(Real, values, target) : noTime()),
  });
  Real.now = noTime;
  Real.prototype.constructor = globalThis.Date;
  delete globalThis.performance;
}

// ---------------------------------------------------------------- shapes and needs

export const number = "number";
export const percent = "percent";
export const string = "text";
export const boolean = "boolean";
export const time = "time";
export const literal = (value) => ({ literal: value });
export const maybe = (shape) => ({ maybe: shape });
export const listOf = (shape) => ({ list: shape });
export const object = (fields) => ({ object: fields });
export const imageAt = (address) => ({ image: address });
export const either = (one, other) => ({ either: [one, other] });

export const clock = (options) => ({ type: "clock", ...options });
export const system = {
  cpu: (options) => ({ type: "system.cpu", ...options }),
  memory: (options) => ({ type: "system.memory", ...options }),
  disks: (options) => ({ type: "system.disks", ...options }),
};
export const files = {
  json: (path, shape, options) => ({ type: "files.json", path, shape, ...options }),
  newest: (path, shape, options) => ({ type: "files.newest", path, shape, ...options }),
};
export const http = {
  get: (address, shape, options) => ({ type: "http.get", address, shape, ...options }),
  image: (address, options) => ({ type: "http.image", address, ...options }),
};
export const setting = {
  text: (title, options) => ({ type: "setting.text", title, ...options }),
  number: (title, options) => ({ type: "setting.number", title, ...options }),
  toggle: (title, options) => ({ type: "setting.toggle", title, ...options }),
  choice: (title, options, more) => ({ type: "setting.choice", title, options, ...more }),
  secret: (title) => ({ type: "setting.secret", title }),
};
export const storage = (shape, initial) => ({ type: "storage", shape, default: initial });
export const link = (address) => ({ type: "link", address });
export const links = (site) => ({ type: "links", site });
export const copy = () => ({ type: "copy" });

// ---------------------------------------------------------------- what's shown

const items = (all) => all.flat(Infinity).filter((item) => item !== null && item !== undefined && item !== false);

export const text = (content, { size, bold, subtle, color, align, wrap, gap } = {}) => ({
  type: "TextBlock",
  text: String(content),
  size,
  weight: bold ? "bolder" : undefined,
  isSubtle: subtle,
  color,
  horizontalAlignment: align,
  wrap,
  spacing: gap,
});
export const title = (content, options) => text(content, { bold: true, ...options });
export const column = (...all) => ({ type: "Container", items: items(all) });
export const box = (...all) => ({ ...column(...all), style: "emphasis" });
/** Next to each other, each as wide as it needs. `fill` takes what's left. */
export const row = (...all) => ({
  type: "ColumnSet",
  columns: items(all).map((item) => (item.type === "Column" ? item : { width: "auto", items: [item] })),
});
export const fill = (...all) => ({ type: "Column", width: 1, items: items(all) });
export const bar = (value, { max = 100, color, gap } = {}) => ({ type: "ProgressBar", value, max, color, spacing: gap });
export const graph = (values, { color, gap } = {}) => ({ type: "Driftglass.Graph", values, color, spacing: gap });

// Functions that can be called later, by number. Those of the last view are kept too,
// because a click can be on its way while there's a new one.
let functions = new Map();
let before = new Map();
let count = 0;
const later = (does) => {
  if (typeof does !== "function") return undefined;
  functions.set(++count, does);
  return count;
};

/** `source` is an import of a file, or comes from the web. */
export const image = (source, { width, align, gap } = {}) => ({
  type: "Driftglass.Image",
  source: source.image,
  width,
  horizontalAlignment: align,
  spacing: gap,
});
/** Under each other, in a part that can be scrolled if it would be higher than `height`. */
export const scroll = (name, { height, gap }, ...all) => ({
  type: "Driftglass.Scroll",
  name,
  height,
  items: items(all),
  spacing: gap,
});

/** `does` is a function, or something from `link`, `links` or `copy`. */
export const button = (label, does, { primary, wide, gap } = {}) => ({
  type: "Driftglass.Button",
  text: String(label),
  ...(typeof does === "function" ? { does: later(does) } : does),
  primary,
  wide,
  spacing: gap,
});
/** `value` is what it starts with, and again whenever it's another one. */
export const input = (name, { value = "", hint, onChange, onEnter, gap } = {}) => ({
  type: "Driftglass.Input",
  name,
  value: String(value),
  hint,
  change: later(onChange),
  enter: later(onEnter),
  spacing: gap,
});

/** Something to draw on, shown as wide as there's room for. */
export const canvas = ({ width = 324, height, onPress, onMove, onKey, gap }, draw) => {
  const shapes = [];
  const add = (...shape) => { shapes.push(shape); };
  draw({
    width,
    height,
    rect: (x, y, w, h, style = {}) => add("rect", x, y, w, h, style),
    circle: (x, y, radius, style = {}) => add("circle", x, y, radius, style),
    arc: (x, y, radius, from, to, style = {}) => add("arc", x, y, radius, from, to, style),
    line: (x1, y1, x2, y2, style = {}) => add("path", [x1, y1, x2, y2], { stroke: "text", ...style }),
    path: (points, style = {}) => add("path", points.flat(), style),
    text: (content, x, y, style = {}) => add("text", String(content), x, y, style),
    image: (source, x, y, w, h) => add("image", source.image, x, y, w, h, {}),
  });
  return {
    type: "Driftglass.Canvas",
    width,
    height,
    shapes,
    press: later(onPress),
    move: later(onMove),
    key: later(onKey),
    spacing: gap,
  };
};

/** Data that can still be on its way, or have failed. */
export const show = (data, view, { loading = "Loading…", failed } = {}) => {
  if (data.state === "ready") return column(view(data.value));
  const message = data.state === "loading" ? loading : (failed ?? data.error);
  return typeof message === "string" ? text(message, { subtle: true, wrap: true }) : message;
};

/** In the user's own time zone and format, which Driftglass fills in. */
export const timeOf = (ms) => `{{TIME(${new Date(ms).toISOString()})}}`;
export const dateOf = (ms) => `{{DATE(${new Date(ms).toISOString()}, SHORT)}}`;

// ----------------------------------------------------------------

export const widget = (description) => description;

/** Not for widgets: gives Driftglass what it calls for every view. */
export const host = (widget) => {
  if (typeof widget?.view !== "function") throw new TypeError("The script has no view");
  const data = {};
  let saved = {};
  const given = {};
  for (const [name, { type }] of Object.entries(widget.needs ?? {})) {
    if (type === "link") given[name] = { open: name };
    else if (type === "links") given[name] = (address) => ({ open: name, address: String(address) });
    else if (type === "copy") given[name] = (content) => ({ copy: name, content: String(content) });
    else if (type === "storage") {
      const set = (value) => { data[name] = saved[name] = value; };
      Object.defineProperty(given, name, { enumerable: true, get: () => ({ value: data[name], set }) });
    } else if (type !== "setting.secret") {
      Object.defineProperty(given, name, { enumerable: true, get: () => data[name] });
    }
  }
  return (request) => {
    const { data: changed, events } = JSON.parse(request);
    Object.assign(data, changed);
    saved = {};
    for (const [number, ...values] of events) (functions.get(number) ?? before.get(number))?.(...values);
    [before, functions] = [functions, new Map()];
    const view = items([widget.view(given)]);
    return JSON.stringify({ view, saved });
  };
};
