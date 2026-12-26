// Run from AuraTerm's root after npm ci. --update intentionally refreshes the
// checked-in reference. Cargo tests themselves require neither Node nor a DOM.
import assert from "node:assert/strict";
import { readFileSync, writeFileSync } from "node:fs";
import { createRequire } from "node:module";
import { resolve } from "node:path";

const require = createRequire(resolve("package.json"));
assert.equal(require("@xterm/xterm/package.json").version, "6.0.0");
const { JSDOM } = require("jsdom");
const { window } = new JSDOM("<main></main>", { pretendToBeVisual: true });
Object.assign(globalThis, { window, document: window.document, self: window });
// Opening the terminal installs the real selection service. Font measurement
// and device-pixel-ratio events are unnecessary for these fixed cell counts.
window.HTMLCanvasElement.prototype.getContext = () => null;
window.matchMedia = () => Object.assign(new window.EventTarget(), {
  addListener() {}, removeListener() {},
});
const { Terminal } = require("@xterm/xterm");
const { Unicode11Addon } = require("@xterm/addon-unicode11");

const cols = 8;
const rows = 3;
const cases = [
  ["cursor", "abcdef\x1b[1;3H!\x1b[K\x1b[2;2HOK", [1, 0], [2, 1]],
  ["unicode", "中e\u0301💰文Z\r\n好", [0, 0], [1, 1]],
  ["wrap", "1234567890abc", [5, 0], [3, 1]],
  ["scroll", "A\r\nB\r\nC\r\nD", [0, 0], [0, 2]],
  ["history", "A\r\nB\r\nC\r\nD", [0, 0], [0, 1], 1],
  ["alternate", "main\x1b[?1049h\x1b[HALT", [0, 0], [2, 0]],
  ["restore", "main\x1b[?1049h\x1b[HALT\x1b[?1049l!", [0, 0], [4, 0]],
  ["rgb", "\x1b[38;2;10;20;30;48;2;11;44;77mR\x1b[0m!", [0, 0], [1, 0]],
];

async function replay([name, input, start, end, scroll = 0]) {
  const term = new Terminal({ cols, rows, allowProposedApi: true, scrollback: 10000 });
  term.loadAddon(new Unicode11Addon());
  term.unicode.activeVersion = "11";

  try {
    await new Promise(resolve => term.write(new TextEncoder().encode(input), resolve));
    if (scroll) term.scrollLines(-scroll);
    term.open(document.querySelector("main"));
    const buffer = term.buffer.active;
    assert.equal(buffer.baseY - buffer.viewportY, scroll);
    const y = buffer.cursorY + buffer.baseY - buffer.viewportY;
    const cursor = y < rows ? [buffer.cursorX, y] : null;
    const colors = [];
    const lines = Array.from({ length: rows }, (_, row) => {
      const line = buffer.getLine(buffer.viewportY + row);
      return Array.from({ length: cols }, (_, col) => {
        const cell = line.getCell(col);
        if (cell.isFgRGB() && cell.isBgRGB()) {
          colors.push([col, row, cell.getFgColor(), cell.getBgColor()]);
        }
        return cell.getWidth() === 0 ? "" : cell.getChars() || " ";
      });
    });
    term.select(start[0], buffer.viewportY + start[1],
      (end[1] - start[1]) * cols + end[0] - start[0] + 1);
    const selected = term.getSelection().replaceAll("\r\n", "\n");
    return { name, input, cols, rows, scroll, start, end, lines, colors, cursor, selected };
  } finally {
    term.dispose();
  }
}

try {
  const fixtures = new URL("xterm.json", import.meta.url);
  const results = [];
  for (const test of cases) results.push(await replay(test));
  if (process.argv.includes("--update")) {
    writeFileSync(fixtures, "[\n" + results.map(x => "  " + JSON.stringify(x)).join(",\n") + "\n]\n");
  } else {
    assert.deepEqual(results, JSON.parse(readFileSync(fixtures, "utf8")));
    console.log(results.length, "xterm.js replay fixtures matched");
  }
} finally {
  window.close();
}
