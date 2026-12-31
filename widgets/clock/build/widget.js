import * as driftglass from "driftglass";
const files = {
  "widget": [{}, (exports, require) => {
"use strict";
Object.defineProperty(exports, "__esModule", { value: true });
const driftglass_1 = require("driftglass");
const TURN = 2 * Math.PI;
exports.default = (0, driftglass_1.widget)({
    id: "clock",
    title: "Clock",
    description: "A clock with hands",
    version: "1.0",
    size: "small",
    needs: {
        now: (0, driftglass_1.clock)({ every: 1 }),
        seconds: driftglass_1.setting.toggle("Show the seconds", { default: true }),
    },
    view: ({ now, seconds }) => {
        const time = new Date(now);
        const [h, m, s] = [time.getHours(), time.getMinutes(), time.getSeconds()];
        return (0, driftglass_1.canvas)({ width: 140, height: 140 }, (g) => {
            const at = (part, length) => [70 + length * Math.sin(part * TURN), 70 - length * Math.cos(part * TURN)];
            const hand = (part, length, style) => g.line(70, 70, ...at(part, length), style);
            g.circle(70, 70, 68, { fill: "#ffffff12" });
            for (let hour = 0; hour < 12; hour++) {
                g.line(...at(hour / 12, 60), ...at(hour / 12, 64), { stroke: hour % 3 ? "subtle" : "text", width: 2 });
            }
            hand((h % 12 + m / 60) / 12, 34, { width: 4 });
            hand((m + s / 60) / 60, 52, { width: 3 });
            if (seconds)
                hand(s / 60, 56, { width: 1.5, stroke: "accent" });
            g.circle(70, 70, 3.5, { fill: "accent" });
        });
    },
});

}],
};
const loaded = {};
const load = (name) => {
  if (loaded[name]) return loaded[name];
  const exports = (loaded[name] = {});
  const [found, run] = files[name];
  run(exports, (from) => (from === "driftglass" ? driftglass : load(found[from])));
  return exports;
};
export default load("widget").default;
