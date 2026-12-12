// What makes one drive's run its own, so two drives can run at once: a port the kernel picked, harness files
// named for this run, and a check that the server answering is the one this drive started.
import { readFileSync, readdirSync, readlinkSync, writeFileSync } from 'node:fs';
import { createServer } from 'node:net';
import { basename } from 'node:path';

/** Names this run's files; distinct across processes and across runs. */
export const RUN = `${process.pid.toString(36)}${Math.random().toString(36).slice(2, 7)}`;

/** A TCP port on 127.0.0.1 that nothing listens on now: the kernel's pick. */
export function freePort() {
  return new Promise((done, fail) => {
    const s = createServer();
    s.unref();
    s.on('error', fail);
    s.listen(0, '127.0.0.1', () => {
      const { port } = s.address();
      s.close(() => done(port));
    });
  });
}

/** This run's harness files under `client`, and the page to open (`page`, a path from the server's root). */
export function harnessFiles(client) {
  return {
    html: `${client}/drive-${RUN}.html`,
    tsx: `${client}/src/drive-${RUN}.tsx`,
    seed: `${client}/src/drive-seed-${RUN}.ts`,
    catalogue: `${client}/public/drive-catalogue-${RUN}.json`,
    page: `drive-${RUN}.html`,
    script: `/src/drive-${RUN}.tsx`,
  };
}

/** Copies a harness (`drive-lib/harness.tsx` or another) to `to`, pointed at this run's seed and catalogue. */
export function copyHarness(from, to, files) {
  const text = readFileSync(from, 'utf8')
    .replaceAll("from './drive-seed'", `from './${basename(files.seed, '.ts')}'`)
    .replaceAll("'/drive-catalogue.json'", `'/${basename(files.catalogue)}'`);
  writeFileSync(to, text);
}

/** The inodes of the sockets listening on `port`, from the kernel's own tables; null where there are none to read. */
function listeningInodes(port) {
  const inodes = new Set();
  let read = false;
  for (const table of ['/proc/net/tcp', '/proc/net/tcp6']) {
    let text;
    try {
      text = readFileSync(table, 'utf8');
    } catch {
      continue;
    }
    read = true;
    for (const line of text.split('\n').slice(1)) {
      const f = line.trim().split(/\s+/);
      if (f.length < 10) continue;
      // local_address is HEX_IP:HEX_PORT; state 0A is LISTEN.
      if (f[3] === '0A' && parseInt(f[1].split(':')[1], 16) === port) inodes.add(f[9]);
    }
  }
  return read ? inodes : null;
}

/** This process and every process it started, by walking each process's parent. */
function ourProcesses() {
  const parent = new Map();
  for (const name of readdirSync('/proc')) {
    if (!/^\d+$/.test(name)) continue;
    try {
      // The command name may hold spaces and brackets: the parent is the second field after its closing bracket.
      const stat = readFileSync(`/proc/${name}/stat`, 'utf8');
      parent.set(Number(name), Number(stat.slice(stat.lastIndexOf(')') + 2).split(' ')[1]));
    } catch {
      // gone already
    }
  }
  const ours = new Set();
  for (const pid of parent.keys()) {
    for (let p = pid, hops = 0; p > 1 && hops < 64; p = parent.get(p) ?? 0, hops += 1) {
      if (p === process.pid) {
        ours.add(pid);
        break;
      }
    }
  }
  return ours;
}

/**
 * Whether what listens on `url`'s port is this drive's own server: a process it started holds the socket.
 * True where the kernel's tables cannot be read (not Linux), so the check never stops a drive it cannot judge.
 */
export function listenerIsOurs(url) {
  const port = Number(new URL(url).port);
  const inodes = listeningInodes(port);
  if (inodes == null) return true;
  if (inodes.size === 0) return false;
  for (const pid of ourProcesses()) {
    let fds;
    try {
      fds = readdirSync(`/proc/${pid}/fd`);
    } catch {
      continue;
    }
    for (const fd of fds) {
      try {
        const m = /^socket:\[(\d+)\]$/.exec(readlinkSync(`/proc/${pid}/fd/${fd}`));
        if (m && inodes.has(m[1])) return true;
      } catch {
        // closed meanwhile
      }
    }
  }
  return false;
}

/** Throws unless `url`'s port is held by this drive's own server; call it once the server has answered. */
export function mustBeOurs(url) {
  if (!listenerIsOurs(url)) {
    throw new Error(`${url} answered, but not from a server this drive started: another process holds port ${new URL(url).port}`);
  }
}
