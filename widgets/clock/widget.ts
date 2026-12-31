import { type Style, canvas, clock, setting, widget } from "driftglass";

const TURN = 2 * Math.PI;

export default widget({
  id: "clock",
  title: "Clock",
  description: "A clock with hands",
  version: "1.0",
  size: "small",
  needs: {
    now: clock({ every: 1 }),
    seconds: setting.toggle("Show the seconds", { default: true }),
  },
  view: ({ now, seconds }) => {
    const time = new Date(now);
    const [h, m, s] = [time.getHours(), time.getMinutes(), time.getSeconds()];
    return canvas({ width: 140, height: 140 }, (g) => {
      const at = (part: number, length: number): [number, number] => [70 + length * Math.sin(part * TURN), 70 - length * Math.cos(part * TURN)];
      const hand = (part: number, length: number, style: Style) => g.line(70, 70, ...at(part, length), style);
      g.circle(70, 70, 68, { fill: "#ffffff12" });
      for (let hour = 0; hour < 12; hour++) {
        g.line(...at(hour / 12, 60), ...at(hour / 12, 64), { stroke: hour % 3 ? "subtle" : "text", width: 2 });
      }
      hand((h % 12 + m / 60) / 12, 34, { width: 4 });
      hand((m + s / 60) / 60, 52, { width: 3 });
      if (seconds) hand(s / 60, 56, { width: 1.5, stroke: "accent" });
      g.circle(70, 70, 3.5, { fill: "accent" });
    });
  },
});
