// Parser-only replay against the *current working directory's* npm ci install.
// Does not attach a DOM, open a PTY or measure interactive latency.
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const { createRequire } = require("node:module");
const dependencies = createRequire(path.resolve("package.json"));
const { Terminal } = dependencies("@xterm/xterm");
const { Unicode11Addon } = dependencies("@xterm/addon-unicode11");

async function replay(filename) {
  const version = dependencies("@xterm/xterm/package.json").version;
  assert.equal(version, "6.0.0", "Run npm ci in the 0.4.2 checkout before replay");
  const cols = 80, rows = 24, scrollback = 10000;
  const term = new Terminal({ cols, rows, scrollback, allowProposedApi: true });
  term.loadAddon(new Unicode11Addon());
  term.unicode.activeVersion = "11";
  const data = fs.readFileSync(filename);
  const stride = data.indexOf(10) + 1;
  assert(stride && data.length % stride === 0, "Expected a complete logs fixture");
  const lines = data.length / stride;
  let parseMs = 0;
  try {
    // Bound each write to less than one scrollback and check every resulting row
    // before it can be evicted. Keep validation outside parser callback timing.
    for (let n = 0; n < lines; n += 1000) {
      const end = Math.min(n + 1000, lines);
      const chunk = data.subarray(n * stride, end * stride);
      const start = performance.now();
      await new Promise(resolve => term.write(chunk, resolve));
      parseMs += performance.now() - start;
      const grid = term.buffer.active;
      const cursor = grid.baseY + grid.cursorY;
      for (let i = n; i < end; i++) {
        const line = grid.getLine(cursor - end + i);
        assert.equal(line.translateToString(true),
          String(i + 1).padStart(9, "0") + " AuraTerm 中文 e\u0301 status=ok");
      }
    }
    console.log(JSON.stringify({ version, cols, rows, scrollback, lines, bytes: data.length,
      parseMs: Number(parseMs.toFixed(2)) }));
  } finally {
    term.dispose();
  }
}

replay(process.argv[2]).catch(error => {
  console.error(error);
  process.exitCode = 1;
});
