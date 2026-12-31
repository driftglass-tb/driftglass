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
  return (request) => JSON.stringify({ view: items([widget.view(JSON.parse(request))]) });
};
