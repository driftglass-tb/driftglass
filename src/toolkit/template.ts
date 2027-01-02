import { button, clock, column, storage, number, text, timeOf, title, widget } from "driftglass";

export default widget({
  id: 'ID',
  title: 'TITLE',
  description: "A new widget",
  version: "1.0",
  size: "small",
  // Everything that it uses, and nothing more. People see this before they turn it on.
  needs: {
    now: clock({ every: 1 }),
    clicks: storage(number, 0),
  },
  view: ({ now, clicks }) =>
    column(
      title(timeOf(now)),
      text(`Clicked ${clicks.value} times`, { subtle: true }),
      button("Click", () => clicks.set(clicks.value + 1), { primary: true }),
    ),
});
