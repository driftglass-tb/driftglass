// The TypeScript compiler, for the tests. `driftglass --widget setup` downloads it.

import { createRequire } from 'node:module';
import { join, resolve } from 'node:path';

const folder = resolve(process.env.DRIFTGLASS_TYPESCRIPT ?? join(process.env.LOCALAPPDATA ?? '.', 'Driftglass', 'toolkit', 'typescript-5.9.3'));
export const load = () => createRequire(import.meta.url)(join(folder, 'lib', 'typescript.js'));
