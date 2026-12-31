import * as driftglass from "driftglass";
const files = {
  "widget": [{}, (exports, require) => {
"use strict";
Object.defineProperty(exports, "__esModule", { value: true });
const driftglass_1 = require("driftglass");
const ClaudeLimit = (0, driftglass_1.object)({ used_percentage: driftglass_1.percent, resets_at: (0, driftglass_1.maybe)(driftglass_1.time) });
const Claude = (0, driftglass_1.object)({
    fetchedAt: driftglass_1.time,
    rate_limits: (0, driftglass_1.object)({ five_hour: (0, driftglass_1.maybe)(ClaudeLimit), seven_day: (0, driftglass_1.maybe)(ClaudeLimit) }),
});
const CodexLimit = (0, driftglass_1.object)({ used_percent: driftglass_1.percent, resets_at: (0, driftglass_1.maybe)(driftglass_1.time), window_minutes: (0, driftglass_1.maybe)(driftglass_1.number) });
const Codex = (0, driftglass_1.maybe)((0, driftglass_1.literal)("codex"));
// Sessions with other providers have empty limits. Those don't match, so they're skipped.
const Session = (0, driftglass_1.object)({
    timestamp: driftglass_1.time,
    payload: (0, driftglass_1.object)({
        type: (0, driftglass_1.literal)("token_count"),
        rate_limits: (0, driftglass_1.either)((0, driftglass_1.object)({ limit_id: Codex, primary: CodexLimit, secondary: (0, driftglass_1.maybe)(CodexLimit) }), (0, driftglass_1.object)({ limit_id: Codex, primary: (0, driftglass_1.maybe)(CodexLimit), secondary: CodexLimit })),
    }),
});
const HOUR = 3_600_000;
/** One of the two limits. Once it has reset, the old percentage says nothing. */
const limit = (name, used, resets, now) => {
    if (used === undefined || (resets !== null && resets <= now))
        return null;
    const when = resets === null ? null : `Resets ${resets - now < 20 * HOUR ? (0, driftglass_1.timeOf)(resets) : (0, driftglass_1.dateOf)(resets)}`;
    return (0, driftglass_1.column)((0, driftglass_1.row)((0, driftglass_1.fill)((0, driftglass_1.text)(name)), (0, driftglass_1.text)(`${Math.round(used)}%`)), (0, driftglass_1.bar)(used, { color: used >= 90 ? "attention" : used >= 70 ? "warning" : "accent", gap: "small" }), when !== null && (0, driftglass_1.text)(when, { size: "small", subtle: true, gap: "small" }));
};
const limits = (name, at, now, all) => {
    const known = all.filter((item) => item !== null);
    return (0, driftglass_1.box)((0, driftglass_1.title)(name), known.length ? known : (0, driftglass_1.text)("No usage found yet.", { subtle: true }), known.length > 0 && now - at > 2 * HOUR && (0, driftglass_1.text)(`From ${(0, driftglass_1.dateOf)(at)}, ${(0, driftglass_1.timeOf)(at)}`, { size: "small", subtle: true }));
};
exports.default = (0, driftglass_1.widget)({
    id: "usage",
    title: "AI usage limits",
    description: "How much of the limits of Claude Code and Codex is used",
    version: "1.0",
    size: "wide",
    needs: {
        now: (0, driftglass_1.clock)({ every: 30 }),
        claude: driftglass_1.files.json("{home}/.claude/usage-cache.json", Claude, { every: 30 }),
        codex: driftglass_1.files.newest("{home}/.codex/sessions/{year}/{month}/{day}/rollout-*.jsonl", Session, {
            by: "timestamp",
            days: 14,
            every: 30,
        }),
    },
    view: ({ now, claude, codex }) => [
        (0, driftglass_1.title)("AI usage limits"),
        (0, driftglass_1.show)(claude, ({ fetchedAt, rate_limits: { five_hour, seven_day } }) => limits("Claude Code", fetchedAt, now, [
            limit("5-hour limit", five_hour?.used_percentage, five_hour?.resets_at ?? null, now),
            limit("Weekly limit", seven_day?.used_percentage, seven_day?.resets_at ?? null, now),
        ]), { failed: (0, driftglass_1.box)((0, driftglass_1.title)("Claude Code"), (0, driftglass_1.text)("Set up the Claude Code status line to see this.", { subtle: true, wrap: true })) }),
        (0, driftglass_1.show)(codex, ({ timestamp, payload: { rate_limits: { primary, secondary } } }) => {
            // Which is which depends on how long they last. Older versions didn't say.
            const lasts = (minutes, other) => {
                const all = [primary, secondary].filter((item) => item !== null);
                const known = all.some((item) => item.window_minutes !== null);
                return known ? all.find((item) => item.window_minutes === minutes) : other;
            };
            const [short, long] = [lasts(300, primary), lasts(10_080, secondary)];
            return limits("Codex", timestamp, now, [
                limit("5-hour limit", short?.used_percent, short?.resets_at ?? null, now),
                limit("Weekly limit", long?.used_percent, long?.resets_at ?? null, now),
            ]);
        }, { failed: (0, driftglass_1.box)((0, driftglass_1.title)("Codex"), (0, driftglass_1.text)("No usage found yet.", { subtle: true })) }),
    ],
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
