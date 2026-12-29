import { mkdir, rename, writeFile } from 'node:fs/promises';
import { homedir } from 'node:os';
import { dirname, join } from 'node:path';

const cachePath = process.env.CLAUDE_USAGE_CACHE || join(homedir(), '.claude', 'usage-cache.json');
let input = '';
for await (const chunk of process.stdin) input += chunk;
let data = {};

try {
  data = JSON.parse(input);
  const source = data.rate_limits || data.usage?.rate_limits;
  if (source) {
    const pick = (window, field) => {
      const used = window?.[field];
      if (!Number.isFinite(used) || used < 0 || used > 100) return null;
      return { used_percentage: used, resets_at: window.resets_at ?? null };
    };
    const value = {
      fetchedAt: new Date().toISOString(),
      rate_limits: {
        five_hour: pick(source.five_hour, 'used_percentage') ?? pick(source.five_hour, 'used_percent'),
        seven_day: pick(source.seven_day, 'used_percentage') ?? pick(source.seven_day, 'used_percent'),
      },
    };
    await mkdir(dirname(cachePath), { recursive: true });
    const temporary = `${cachePath}.${process.pid}.tmp`;
    await writeFile(temporary, `${JSON.stringify(value)}\n`, { mode: 0o600 });
    await rename(temporary, cachePath);
  }
} catch { /* Keep the status-line hook quiet if input is not valid JSON. */ }

const context = data?.context_window;
const used = context?.used_percentage;
if (Number.isFinite(used)) console.log(`Context ${Math.round(used)}%`);
else console.log(data?.model?.display_name || 'Claude Code');
