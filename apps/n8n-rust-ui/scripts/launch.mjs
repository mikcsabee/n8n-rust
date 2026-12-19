import { createServer } from 'node:http';
import { once } from 'node:events';
import { isAbsolute, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { parseArgs } from 'node:util';
import { Server } from 'socket.io';
import { projectFile, sessionCookie, validSession, sessionRoom } from './location.mjs';
import { command } from './command.mjs';

const { values } = parseArgs({ options: {
  project: { type: 'string' }, bin: { type: 'string' }, port: { type: 'string' }, host: { type: 'string' },
} });
const file = await projectFile(values.project ?? process.env.N8N_RUST_PROJECT);
process.env.N8N_RUST_PROJECT = file;
const bin = values.bin ?? process.env.N8N_RUST_BIN;
if (bin) process.env.N8N_RUST_BIN = isAbsolute(bin) ? bin : resolve(bin);
process.env.N8N_RUST_WORKER = fileURLToPath(new URL('./job.worker.mjs', import.meta.url));
if (process.env.N8N_RUST_RECORDER) process.env.N8N_RUST_RECORDER = resolve(process.env.N8N_RUST_RECORDER);
const { value, code } = await command({
  exe: process.env.N8N_RUST_BIN ?? 'n8n-rust',
  args: ['--project', file, '--json', 'project', 'describe'],
  cwd: process.cwd(), env: process.env, timeout: 15_000,
});
if (code !== 0 || value.schema !== 1 || value.protocol !== 1) {
  throw new Error('Cannot launch with the selected project and CLI protocol');
}

const host = values.host ?? '127.0.0.1';
const port = Number(values.port ?? process.env.PORT ?? 4173);
if (!Number.isInteger(port) || port < 0 || port > 65535) throw new Error('Invalid listen port');
let handler;
let origin;
const server = createServer((req, res) => {
  if (!handler) return res.writeHead(503).end();
  if (req.headers.host !== origin.host) return res.writeHead(403).end();
  handler(req, res);
});
const io = new Server(server, {
  allowRequest(req, done) {
    done(null, !!origin && req.headers.host === origin.host
      && (!req.headers.origin || req.headers.origin === origin.origin));
  },
});
io.use((socket, next) => {
  const match = (socket.request.headers.cookie ?? '').split(';').map(part => part.trim())
    .find(part => part.startsWith(sessionCookie + '='));
  const session = match?.slice(sessionCookie.length + 1);
  if (!validSession(session)) return next(new Error('No workbench session'));
  socket.data.session = session;
  next();
});
io.on('connection', socket => socket.join(sessionRoom(socket.data.session)));
globalThis.n8nRustJobEvent = (session, job) => io.to(sessionRoom(session)).emit('job', job);
server.listen(port, host);
await once(server, 'listening');
try {
  const url = `http://${host.includes(':') ? '[' + host + ']' : host}:${server.address().port}`;
  origin = new URL(process.env.ORIGIN || url);
  process.env.ORIGIN = origin.origin;
  ({ handler } = await import('../build/handler.js'));
  console.log(`Workbench ready at ${origin.origin}`);
} catch (error) {
  io.close();
  throw error;
}
for (const signal of ['SIGINT', 'SIGTERM']) process.once(signal, () => io.close(() => process.exit(0)));
