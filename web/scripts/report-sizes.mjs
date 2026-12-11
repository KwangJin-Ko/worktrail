// Prints raw and gzip sizes for every file in dist/assets, and the first-screen total
// (the entry script plus everything index.html and the entry import statically).
import { readFile, readdir } from 'node:fs/promises';
import { gzipSync } from 'node:zlib';
import { fileURLToPath } from 'node:url';
import path from 'node:path';

const dist = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..', 'dist');
const assets = path.join(dist, 'assets');
const kb = (n) => (n / 1024).toFixed(2).padStart(8) + ' kB';

let names;
try {
  names = (await readdir(assets)).sort();
} catch {
  console.error('dist/assets not found - run "npm run build" first');
  process.exit(1);
}

const rows = [];
for (const name of names) {
  const buf = await readFile(path.join(assets, name));
  rows.push({ name, raw: buf.length, gzip: gzipSync(buf, { level: 9 }).length, text: buf.toString('utf8') });
}
const byName = new Map(rows.map((r) => [r.name, r]));

// Static import graph from the entry: "import ... from './x.js'" and bare "import './x.js'".
// Dynamic import() calls are the lazy chunks and are deliberately not followed.
const html = await readFile(path.join(dist, 'index.html'), 'utf8');
const first = new Set();
for (const m of html.matchAll(/(?:src|href)="\/?assets\/([^"]+)"/g)) first.add(m[1]);
const queue = [...first].filter((n) => n.endsWith('.js'));
while (queue.length) {
  const row = byName.get(queue.pop());
  if (!row) continue;
  for (const m of row.text.matchAll(/(?:^|[;}\s])import\s*(?:[^'"()]*?\sfrom\s*)?["']\.\/([^"']+\.js)["']/g)) {
    if (!first.has(m[1])) {
      first.add(m[1]);
      queue.push(m[1]);
    }
  }
}

for (const ext of ['.js', '.css']) {
  console.log(ext === '.js' ? 'JavaScript' : '\nCSS');
  for (const r of rows.filter((x) => x.name.endsWith(ext)).sort((a, b) => b.gzip - a.gzip)) {
    console.log(`  ${first.has(r.name) ? '*' : ' '} ${r.name.padEnd(40)} ${kb(r.raw)}  gzip ${kb(r.gzip)}`);
  }
}
const sum = (ext) => rows.filter((r) => first.has(r.name) && r.name.endsWith(ext)).reduce((a, r) => a + r.gzip, 0);
console.log(`\n* first screen (static imports of the entry): JS ${kb(sum('.js')).trim()} gzip, CSS ${kb(sum('.css')).trim()} gzip`);
