import { button, column, fill, http, link, listOf, number, object, row, setting, show, string, text, title, widget } from "driftglass";

const Weather = object({
  name: string,
  weather: listOf(object({ description: string })),
  main: object({ temp: number, feels_like: number, humidity: number }),
});

export default widget({
  id: "weather",
  title: "Weather",
  description: "The weather in your city, from openweathermap.org",
  version: "1.0",
  size: "small",
  needs: {
    city: setting.text("City", { default: "Amsterdam" }),
    unit: setting.choice("Temperature", ["metric", "imperial"]),
    key: setting.secret("Key from openweathermap.org"),
    weather: http.get("https://api.openweathermap.org/data/2.5/weather?q={city}&units={unit}&appid={key}", Weather, { every: 600 }),
    more: link("https://openweathermap.org/"),
  },
  view: ({ weather, unit, more }) => {
    const degrees = (value: number) => `${Math.round(value)}°${unit === "metric" ? "C" : "F"}`;
    return column(
      show(weather, ({ name, weather: [now], main }) => [
        title(name),
        text(degrees(main.temp), { size: "extraLarge", gap: "small" }),
        now && text(now.description, { subtle: true, wrap: true, gap: "small" }),
        row(fill(text("Feels like", { size: "small", subtle: true })), text(degrees(main.feels_like), { size: "small" })),
      ]),
      button("More", more),
    );
  },
});
