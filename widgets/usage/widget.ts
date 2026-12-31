import {
  type Element, type Item, bar, box, clock, column, dateOf, either, files, fill, literal, maybe, number, object, percent, row, show, text, time,
  timeOf, title, widget,
} from "driftglass";

const ClaudeLimit = object({ used_percentage: percent, resets_at: maybe(time) });
const Claude = object({
  fetchedAt: time,
  rate_limits: object({ five_hour: maybe(ClaudeLimit), seven_day: maybe(ClaudeLimit) }),
});

const CodexLimit = object({ used_percent: percent, resets_at: maybe(time), window_minutes: maybe(number) });
const Codex = maybe(literal("codex"));
// Sessions with other providers have empty limits. Those don't match, so they're skipped.
const Session = object({
  timestamp: time,
  payload: object({
    type: literal("token_count"),
    rate_limits: either(
      object({ limit_id: Codex, primary: CodexLimit, secondary: maybe(CodexLimit) }),
      object({ limit_id: Codex, primary: maybe(CodexLimit), secondary: CodexLimit }),
    ),
  }),
});

const HOUR = 3_600_000;

/** One of the two limits. Once it has reset, the old percentage says nothing. */
const limit = (name: string, used: number | undefined, resets: number | null, now: number): Element | null => {
  if (used === undefined || (resets !== null && resets <= now)) return null;
  const when = resets === null ? null : `Resets ${resets - now < 20 * HOUR ? timeOf(resets) : dateOf(resets)}`;
  return column(
    row(fill(text(name)), text(`${Math.round(used)}%`)),
    bar(used, { color: used >= 90 ? "attention" : used >= 70 ? "warning" : "accent", gap: "small" }),
    when !== null && text(when, { size: "small", subtle: true, gap: "small" }),
  );
};

const limits = (name: string, at: number, now: number, all: readonly Item[]) => {
  const known = all.filter((item) => item !== null);
  return box(
    title(name),
    known.length ? known : text("No usage found yet.", { subtle: true }),
    known.length > 0 && now - at > 2 * HOUR && text(`From ${dateOf(at)}, ${timeOf(at)}`, { size: "small", subtle: true }),
  );
};

export default widget({
  id: "usage",
  title: "AI usage limits",
  description: "How much of the limits of Claude Code and Codex is used",
  version: "1.0",
  size: "wide",
  needs: {
    now: clock({ every: 30 }),
    claude: files.json("{home}/.claude/usage-cache.json", Claude, { every: 30 }),
    codex: files.newest("{home}/.codex/sessions/{year}/{month}/{day}/rollout-*.jsonl", Session, {
      by: "timestamp",
      days: 14,
      every: 30,
    }),
  },
  view: ({ now, claude, codex }) => [
    title("AI usage limits"),
    show(
      claude,
      ({ fetchedAt, rate_limits: { five_hour, seven_day } }) =>
        limits("Claude Code", fetchedAt, now, [
          limit("5-hour limit", five_hour?.used_percentage, five_hour?.resets_at ?? null, now),
          limit("Weekly limit", seven_day?.used_percentage, seven_day?.resets_at ?? null, now),
        ]),
      { failed: box(title("Claude Code"), text("Set up the Claude Code status line to see this.", { subtle: true, wrap: true })) },
    ),
    show(
      codex,
      ({ timestamp, payload: { rate_limits: { primary, secondary } } }) => {
        // Which is which depends on how long they last. Older versions didn't say.
        const lasts = (minutes: number, other: typeof primary) => {
          const all = [primary, secondary].filter((item) => item !== null);
          const known = all.some((item) => item.window_minutes !== null);
          return known ? all.find((item) => item.window_minutes === minutes) : other;
        };
        const [short, long] = [lasts(300, primary), lasts(10_080, secondary)];
        return limits("Codex", timestamp, now, [
          limit("5-hour limit", short?.used_percent, short?.resets_at ?? null, now),
          limit("Weekly limit", long?.used_percent, long?.resets_at ?? null, now),
        ]);
      },
      { failed: box(title("Codex"), text("No usage found yet.", { subtle: true })) },
    ),
  ],
});
