import { access, realpath } from 'node:fs/promises';
import { dirname, join, resolve } from 'node:path';

export async function projectFile(explicit, cwd = process.cwd()) {
  if (explicit) return realpath(resolve(cwd, explicit));
  let dir = cwd;
  while (true) {
    const file = join(dir, 'n8n-rust.toml');
    try { await access(file); return await realpath(file); }
    catch (error) {
      if (error.code !== 'ENOENT') throw error;
      const parent = dirname(dir);
      if (parent === dir) throw new Error('No n8n-rust.toml found. Supply --project at launch.');
      dir = parent;
    }
  }
}

export const sessionCookie = 'n8n_rust_session';
export const validSession = value => typeof value === 'string' && /^[a-f0-9]{64}$/.test(value);
export const sessionRoom = value => 'session:' + value;
