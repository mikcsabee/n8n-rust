import { parentPort, workerData } from 'node:worker_threads';
import { command } from './command.mjs';

try {
  parentPort.postMessage(await command(workerData));
} catch (error) {
  parentPort.postMessage({ code: null, value: { ok: false, status: 'incomplete', error: error.message } });
}
