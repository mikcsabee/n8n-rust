import { spawn } from 'node:child_process';

const limit = 8 * 1024 * 1024;

/** @param {{exe:string, args:string[], cwd:string, env:NodeJS.ProcessEnv, stdin?:string, timeout?:number}} job */
export function command(job) {
  return new Promise((resolve, reject) => {
    const child = spawn(job.exe, job.args, {
      cwd: job.cwd, env: job.env, windowsHide: true, shell: false,
      stdio: ['pipe', 'pipe', 'ignore'],
    });
    let count = 0;
    let stopped = '';
    const chunks = [];
    const timer = setTimeout(() => {
      stopped = 'The CLI timed out';
      child.kill();
    }, job.timeout ?? 300_000);
    child.once('error', () => { clearTimeout(timer); reject(new Error('Cannot start the CLI')); });
    child.stdin.on('error', () => {});
    child.stdin.end(job.stdin);
    child.stdout.on('data', chunk => {
      count += chunk.length;
      if (count > limit) { stopped = 'CLI output exceeded 8 MiB'; child.kill(); }
      else chunks.push(chunk);
    });
    child.once('close', code => {
      clearTimeout(timer);
      if (stopped) return reject(new Error(stopped));
      try {
        const value = JSON.parse(Buffer.concat(chunks).toString('utf8'));
        if (!value || Array.isArray(value) || typeof value !== 'object') throw new Error();
        resolve({ code, value });
      } catch {
        reject(new Error('The CLI returned an invalid response'));
      }
    });
  });
}
