import { createReadStream } from 'node:fs';
import { readFile, readdir } from 'node:fs/promises';
import { createServer } from 'node:http';
import { join } from 'node:path';
import { createInterface } from 'node:readline';

const host = '127.0.0.1';
const port = Number(process.env.USAGE_WIDGET_PORT || 48733);
const sessions = process.env.CODEX_SESSIONS_DIR || join(process.env.USERPROFILE || process.env.HOME, '.codex', 'sessions');
const claudeCache = process.env.CLAUDE_USAGE_CACHE || join(process.env.USERPROFILE || process.env.HOME, '.claude', 'usage-cache.json');
const staleAfterMs = 2 * 60 * 60 * 1000;
const lookbackDays = 14;
let cachedCodex;
let lastScan = 0;

function resetAt(value) {
  if (value == null || value === '') return null;
  const numeric = Number(value);
  const time = Number.isFinite(numeric) ? (numeric < 1e12 ? numeric * 1000 : numeric) : Date.parse(value);
  return Number.isFinite(time) && time > 0 ? new Date(time).toISOString() : null;
}

function normalizeWindow(window) {
  const used = window?.used_percent;
  if (!Number.isFinite(used) || used < 0 || used > 100) return null;
  return { usedPercent: used, resetsAt: resetAt(window.resets_at) };
}

async function readClaude() {
  try {
    const text = await readFile(claudeCache, 'utf8');
    const data = JSON.parse(text.replace(/^\uFEFF/, ''));
    const fetchedAt = Date.parse(data.fetchedAt) || Number(data.fetchedAt) || null;
    return {
      fetchedAt,
      short: normalizeWindow({ used_percent: data.rate_limits?.five_hour?.used_percentage, resets_at: data.rate_limits?.five_hour?.resets_at }),
      long: normalizeWindow({ used_percent: data.rate_limits?.seven_day?.used_percentage, resets_at: data.rate_limits?.seven_day?.resets_at }),
    };
  } catch { return { fetchedAt: null, short: null, long: null }; }
}

function codexWindows(limits) {
  let short = null;
  let long = null;
  const entries = [limits?.primary, limits?.secondary].filter(Boolean);
  const hasDurations = entries.some(w => w.window_minutes != null || w.windowDurationMins != null);
  for (const window of entries) {
    const minutes = Number(window.window_minutes ?? window.windowDurationMins);
    if (minutes === 300) short = normalizeWindow(window);
    if (minutes === 10080) long = normalizeWindow(window);
  }
  if (!hasDurations) {
    short = normalizeWindow(limits?.primary);
    long = normalizeWindow(limits?.secondary);
  }
  return { short, long };
}

async function newestCodexSnapshot(now = Date.now()) {
  let newest = null;
  for (let offset = 0; offset < lookbackDays; offset++) {
    const day = new Date(now - offset * 86400000);
    const folder = join(sessions, String(day.getFullYear()), String(day.getMonth() + 1).padStart(2, '0'), String(day.getDate()).padStart(2, '0'));
    let names;
    try { names = await readdir(folder); } catch { continue; }
    for (const name of names.filter(n => n.startsWith('rollout-') && n.endsWith('.jsonl'))) {
      const file = join(folder, name);
      try {
        const lines = createInterface({ input: createReadStream(file), crlfDelay: Infinity });
        for await (const line of lines) {
          if (!line.includes('"rate_limits"')) continue;
          try {
            const event = JSON.parse(line);
            const payload = event.payload;
            const time = Date.parse(event.timestamp);
            const limits = payload?.rate_limits;
            if (payload?.type !== 'token_count' || !limits || !Number.isFinite(time) || time > now + 60000) continue;
            if (limits.limit_id && limits.limit_id !== 'codex') continue;
            if (!newest || time > newest.fetchedAt) newest = { fetchedAt: time, ...codexWindows(limits) };
          } catch { /* Ignore partial or malformed records. */ }
        }
      } catch { /* A session may be rotating while it is read. */ }
    }
  }
  return newest;
}

function sourceStatus(source, now) {
  if (!source.fetchedAt || (!source.short && !source.long)) return 'missing';
  return now - source.fetchedAt > staleAfterMs ? 'stale' : 'available';
}

async function usage() {
  const now = Date.now();
  if (!cachedCodex || now - lastScan > 8000) {
    cachedCodex = await newestCodexSnapshot(now);
    lastScan = now;
  }
  const codex = cachedCodex || { fetchedAt: null, short: null, long: null };
  const claude = await readClaude();
  const claudeStatus = !claude.fetchedAt || (!claude.short && !claude.long)
    ? 'not-configured'
    : sourceStatus(claude, now);
  return {
    updatedAt: new Date(now).toISOString(),
    claude: { ...claude, status: claudeStatus },
    codex: { ...codex, status: sourceStatus(codex, now) },
  };
}

const server = createServer(async (request, response) => {
  response.setHeader('Access-Control-Allow-Origin', '*');
  response.setHeader('Access-Control-Allow-Methods', 'GET, OPTIONS');
  response.setHeader('Access-Control-Allow-Headers', 'Content-Type');
  response.setHeader('Access-Control-Allow-Private-Network', 'true');
  response.setHeader('Cache-Control', 'no-store');
  if (request.method === 'OPTIONS') { response.writeHead(204).end(); return; }
  if (request.method !== 'GET' || request.url !== '/v1/usage') {
    response.writeHead(404, { 'Content-Type': 'application/json' }).end('{"error":"not_found"}');
    return;
  }
  try {
    response.writeHead(200, { 'Content-Type': 'application/json; charset=utf-8' });
    response.end(JSON.stringify(await usage()));
  } catch {
    response.writeHead(500, { 'Content-Type': 'application/json' }).end('{"error":"usage_read_failed"}');
  }
});

server.listen(port, host, () => console.log(`Usage widget data source listening on http://${host}:${port}/v1/usage`));
