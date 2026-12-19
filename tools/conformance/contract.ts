/** Data-only adapter for the Rust InputContract. */
import { sortKeys } from './fake-openrouter.js';
export interface InputContract {
  defaults: Record<string, unknown>;
  fields: Array<{ name: string; required: boolean; ty: 'number' | 'boolean' | 'string' | 'json' }>;
}

export function resolveInputs(
  defaults: Record<string, unknown>,
  overrides: Record<string, unknown>,
  contract?: InputContract,
) {
  const item = { ...defaults, ...overrides };
  if (!contract) return item;
  if (JSON.stringify(sortKeys(contract.defaults)) !== JSON.stringify(sortKeys(defaults))) {
    throw new Error('Input contract defaults differ from the staged workflow');
  }
  const names = new Set<string>();
  for (const { name, required, ty } of contract.fields) {
    if (names.has(name) || !['number', 'boolean', 'string', 'json'].includes(ty)) {
      throw new Error('Invalid input contract');
    }
    names.add(name);
    if (!Object.hasOwn(item, name)) {
      if (required) throw new Error('Missing input ' + name);
    } else if (ty !== 'json' && (required || item[name] !== null) && typeof item[name] !== ty) {
      throw new Error('Expected ' + ty + ' for ' + name);
    }
  }
  for (const key of Object.keys(item)) {
    if (!names.has(key)) throw new Error('Unknown input ' + key);
  }
  return item;
}
