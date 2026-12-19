import { execFileSync } from 'node:child_process';
import { writeFile } from 'node:fs/promises';
import { join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

const root = fileURLToPath(new URL('../../../',import.meta.url));
const bin = resolve(process.env.N8N_RUST_BIN ?? join(root,'target','debug',process.platform==='win32'?'n8n-rust.exe':'n8n-rust'));
const config = join(root,'n8n-rust.example.toml');
const call = (...args) => JSON.parse(execFileSync(bin,['--project',config,'--json',...args],{encoding:'utf8'}));
const {schema,protocol,flows} = call('project','describe');
const {tests} = call('lab','parse','--flow','parcel');
const catalog = {schema,protocol,flows:flows.map(({slug,label,lab}) => ({slug,label,lab}))};
const lab = tests.map(({title,inputs,valid}) => ({title,inputs,valid}));

await writeFile(new URL('./fixtures.ts',import.meta.url),`// Generated from the synthetic CLI by generate-fixtures.mjs.
import type { Catalog, CatalogFlow, LabCase } from '../src/lib/types/workbench';

export const catalog = ${JSON.stringify(catalog,null,2)} satisfies Pick<Catalog,'schema'|'protocol'> & {
  flows: Pick<CatalogFlow,'slug'|'label'|'lab'>[];
};

export const labCases = ${JSON.stringify(lab,null,2)} satisfies LabCase[];
`);
