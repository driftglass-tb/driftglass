import * as driftglass from "driftglass";
const files = {
  "widget": [{}, (exports, require) => {
"use strict";
Object.defineProperty(exports, "__esModule", { value: true });
const driftglass_1 = require("driftglass");
const Weather = (0, driftglass_1.object)({
    name: driftglass_1.string,
    weather: (0, driftglass_1.listOf)((0, driftglass_1.object)({ description: driftglass_1.string })),
    main: (0, driftglass_1.object)({ temp: driftglass_1.number, feels_like: driftglass_1.number, humidity: driftglass_1.number }),
});
exports.default = (0, driftglass_1.widget)({
    id: "weather",
    title: "Weather",
    description: "The weather in your city, from openweathermap.org",
    version: "1.0",
    size: "small",
    needs: {
        city: driftglass_1.setting.text("City", { default: "Amsterdam" }),
        unit: driftglass_1.setting.choice("Temperature", ["metric", "imperial"]),
        key: driftglass_1.setting.secret("Key from openweathermap.org"),
        weather: driftglass_1.http.get("https://api.openweathermap.org/data/2.5/weather?q={city}&units={unit}&appid={key}", Weather, { every: 600 }),
        more: (0, driftglass_1.link)("https://openweathermap.org/"),
    },
    view: ({ weather, unit, more }) => {
        const degrees = (value) => `${Math.round(value)}°${unit === "metric" ? "C" : "F"}`;
        return (0, driftglass_1.column)((0, driftglass_1.show)(weather, ({ name, weather: [now], main }) => [
            (0, driftglass_1.title)(name),
            (0, driftglass_1.text)(degrees(main.temp), { size: "extraLarge", gap: "small" }),
            now && (0, driftglass_1.text)(now.description, { subtle: true, wrap: true, gap: "small" }),
            (0, driftglass_1.row)((0, driftglass_1.fill)((0, driftglass_1.text)("Feels like", { size: "small", subtle: true })), (0, driftglass_1.text)(degrees(main.feels_like), { size: "small" })),
        ]), (0, driftglass_1.button)("More", more));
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
