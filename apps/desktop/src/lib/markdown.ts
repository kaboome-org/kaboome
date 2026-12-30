// Markdown of the assistant's answers as a tree, which Markdown.svelte renders as
// elements. Nothing here makes HTML: whatever the model wrote, or repeats from an
// invitation, is text unless it became one of these nodes.
//
// A subset of GitHub's Markdown, as models write it. Differences on purpose: a line
// break stays one, numbers in lists stay as written, images are only their text.

export type Inline =
  | { t: "text"; v: string }
  | { t: "code"; v: string }
  | { t: "strong"; c: Inline[] }
  | { t: "em"; c: Inline[] }
  | { t: "del"; c: Inline[] }
  | { t: "link"; url: string; c: Inline[] }
  | { t: "br" };

export type Align = "left" | "center" | "right" | null;

export type Item = { value: number; checked: boolean | null; c: Block[] };

export type Block =
  | { t: "p"; c: Inline[] }
  | { t: "h"; level: number; c: Inline[] }
  | { t: "list"; ordered: boolean; items: Item[] }
  | { t: "code"; v: string }
  | { t: "quote"; c: Block[] }
  | { t: "hr" }
  | { t: "table"; align: Align[]; head: Inline[][]; rows: Inline[][][] };

/** Deeper than anybody writes; beyond it, text stays text. */
const MAX_DEPTH = 8;

export function parseMarkdown(text: string): Block[] {
  const lines = text
    .replace(/\r\n?/g, "\n")
    .split("\n")
    .map((l) => (l.includes("\t") ? l.replace(/\t/g, "    ") : l));
  return blocks(lines, 0);
}

/** The address if the chat may offer it as a link: https, no user name that poses as
 *  the host (`https://google.com@example.org`), and not on this computer or in the
 *  user's network, where a stranger's text has no business (#170). */
export function safeLink(raw: string): string | null {
  if (!/^https:\/\//i.test(raw)) return null;
  try {
    const u = new URL(raw);
    return u.protocol === "https:" && isPublic(u.hostname) && !u.username && !u.password ? u.href : null;
  } catch {
    return null;
  }
}

/** `host` as `URL` writes it: lower case, and IPv4 in any notation as four numbers. A
 *  name that leads to a local address all the same cannot be told without asking for it. */
function isPublic(host: string): boolean {
  // Of IPv6 only what is given out worldwide, without the range that wraps IPv4.
  if (host.startsWith("[")) return /^\[[23]/.test(host) && !host.startsWith("[2002:");
  const v4 = /^(\d+)\.(\d+)\.\d+\.\d+$/.exec(host);
  if (v4) {
    const [a, b] = [Number(v4[1]), Number(v4[2])];
    const local = a === 0 || a === 10 || a === 127 || a >= 224 || (a === 100 && b >= 64 && b < 128) || (a === 169 && b === 254) || (a === 172 && b >= 16 && b < 32) || (a === 192 && b === 168);
    return !local;
  }
  const name = host.replace(/\.$/, "");
  // A name without a dot is one of the local network, e.g. the router's.
  // `fritz.box` and `speedport.ip` are the usual routers in Germany.
  return name.includes(".") && !/\.(localhost|local|localdomain|lan|home|internal|intranet|home\.arpa)$|(^|\.)(fritz\.box|speedport\.ip)$/.test(name);
}

// ---------------------------------------------------------------- blocks

const FENCE = /^ *(`{3,}|~{3,})([^`]*)$/;
const HEADING = /^ {0,3}(#{1,6}) +(\S.*)$/;
const RULE = /^ {0,3}(?:(?:\* *){3,}|(?:- *){3,}|(?:_ *){3,})$/;
const ITEM = /^( *)(?:([-*+])|(\d{1,9})[.)])( +)(\S.*)$/;

const blank = (l: string) => l.trim() === "";
const indent = (l: string) => l.length - l.trimStart().length;

function blocks(lines: string[], depth: number): Block[] {
  if (depth > MAX_DEPTH) return [{ t: "p", c: [{ t: "text", v: lines.join("\n") }] }];
  const out: Block[] = [];
  let i = 0;
  while (i < lines.length) {
    const line = lines[i];
    let m;
    if (blank(line)) {
      i++;
    } else if ((m = FENCE.exec(line))) {
      const body: string[] = [];
      const pad = indent(line);
      for (i++; i < lines.length && !closes(lines[i], m[1]); i++) body.push(lines[i].slice(Math.min(pad, indent(lines[i]))));
      i++;
      out.push({ t: "code", v: body.join("\n") });
    } else if ((m = HEADING.exec(line))) {
      out.push({ t: "h", level: m[1].length, c: inline(withoutHashes(m[2])) });
      i++;
    } else if (RULE.test(line)) {
      out.push({ t: "hr" });
      i++;
    } else if (line.trimStart().startsWith(">")) {
      const body: string[] = [];
      for (; i < lines.length && lines[i].trimStart().startsWith(">"); i++) body.push(lines[i].trimStart().slice(1).replace(/^ /, ""));
      out.push({ t: "quote", c: blocks(body, depth + 1) });
    } else if (ITEM.test(line)) {
      const [list, next] = parseList(lines, i, depth);
      out.push(list);
      i = next;
    } else if (isTable(lines, i)) {
      const align = cells(lines[i + 1]).map(alignment);
      const head = cells(line).map((c) => inline(c));
      const rows: Inline[][][] = [];
      // Short rows stay short: filling them up could make a few bytes a huge table.
      for (i += 2; i < lines.length && lines[i].includes("|"); i++) rows.push(cells(lines[i]).map((c) => inline(c)));
      out.push({ t: "table", align, head, rows });
    } else {
      const body = [line.trim()];
      for (i++; i < lines.length && !blank(lines[i]) && !starts(lines, i); i++) body.push(lines[i].trim());
      out.push({ t: "p", c: inline(body.join("\n")) });
    }
  }
  return out;
}

/** Whether a block other than a paragraph begins here. */
function starts(lines: string[], i: number): boolean {
  const l = lines[i];
  return FENCE.test(l) || HEADING.test(l) || RULE.test(l) || ITEM.test(l) || l.trimStart().startsWith(">") || isTable(lines, i);
}

function closes(line: string, fence: string): boolean {
  const l = line.trim();
  return l.length >= fence.length && l === fence[0].repeat(l.length);
}

/** `## Title ##` */
function withoutHashes(s: string): string {
  const t = s.trimEnd();
  let end = t.length;
  while (t[end - 1] === "#") end--;
  return end < t.length && t[end - 1] === " " ? t.slice(0, end).trimEnd() : t;
}

function parseList(lines: string[], from: number, depth: number): [Block, number] {
  const first = ITEM.exec(lines[from])!;
  const base = first[1].length;
  const ordered = first[2] === undefined;
  const items: Item[] = [];
  let i = from;
  for (;;) {
    const m = i < lines.length ? ITEM.exec(lines[i]) : null;
    // One blank off is a slip, two are a level.
    if (!m || RULE.test(lines[i]) || (m[2] === undefined) !== ordered || Math.abs(m[1].length - base) > 1) break;
    const box = /^\[([ xX])\] +(?=\S)/.exec(m[5]);
    const body = [box ? m[5].slice(box[0].length) : m[5]];
    const offset = lines[i].length - m[5].length;
    i++;
    while (i < lines.length) {
      let next = i;
      while (next < lines.length && blank(lines[next])) next++;
      if (next === lines.length || indent(lines[next]) < base + 2) break;
      for (; i < next; i++) body.push("");
      body.push(lines[i].slice(Math.min(offset, indent(lines[i]))));
      i++;
    }
    items.push({ value: Number(m[3] ?? 0), checked: box ? box[1] !== " " : null, c: blocks(body, depth + 1) });
    // Blank lines between items belong to the list.
    let next = i;
    while (next < lines.length && blank(lines[next])) next++;
    if (next < lines.length && ITEM.test(lines[next])) i = next;
  }
  // The numbers stay as written, also equal ones: they may be dates.
  return [{ t: "list", ordered, items }, i];
}

function isTable(lines: string[], i: number): boolean {
  if (!lines[i].includes("|") || i + 1 >= lines.length || !lines[i + 1].includes("-")) return false;
  const rule = cells(lines[i + 1]);
  return rule.every((c) => /^:?-+:?$/.test(c)) && rule.length === cells(lines[i]).length;
}

function alignment(rule: string): Align {
  const [l, r] = [rule.startsWith(":"), rule.endsWith(":")];
  return l && r ? "center" : r ? "right" : l ? "left" : null;
}

/** The cells of a row; `\|` is a character, not a border. */
function cells(line: string): string[] {
  const l = line.trim();
  const out: string[] = [];
  let cell = "";
  for (let i = l.startsWith("|") ? 1 : 0; i < l.length; i++) {
    if (l[i] === "\\" && l[i + 1] === "|") {
      cell += "|";
      i++;
    } else if (l[i] === "|") {
      out.push(cell.trim());
      cell = "";
      if (i === l.length - 1) return out;
    } else cell += l[i];
  }
  out.push(cell.trim());
  return out;
}

// ---------------------------------------------------------------- inline

const PUNCTUATION = /[!-/:-@[-`{-~]/;
const WORD = /[\p{L}\p{N}]/u;
const BREAK = /<br *\/?>/iy;
/** `(address)` or `(<address> "title")`, with balanced brackets inside the address. */
const TARGET = /\( *(?:<([^<>\n]*)>|([^\s()]*(?:\([^\s()]*\)[^\s()]*)*))(?:\s+(?:"[^"\n]{0,300}"|'[^'\n]{0,300}'))? *\)/y;
const ADDRESS = /https:\/\/[^\s<>"`|\\]+/iy;

function at(re: RegExp, s: string, i: number): RegExpExecArray | null {
  re.lastIndex = i;
  return re.exec(s);
}

export function inline(s: string, depth = 0): Inline[] {
  const out: Inline[] = [];
  let text = "";
  const push = (n: Inline) => {
    if (text) out.push({ t: "text", v: text });
    text = "";
    out.push(n);
  };
  if (depth > MAX_DEPTH) return [{ t: "text", v: s }];
  const brackets = matching(s);
  /** Marks with no end from here on: not searched for again. */
  const open = new Set<string>();

  let i = 0;
  while (i < s.length) {
    const c = s[i];
    let m;
    if (c === "\\" && i + 1 < s.length && PUNCTUATION.test(s[i + 1])) {
      text += s[i + 1];
      i += 2;
    } else if (c === "\n") {
      push({ t: "br" });
      i++;
    } else if (c === "<" && (m = at(BREAK, s, i))) {
      push({ t: "br" });
      i += m[0].length;
    } else if (c === "`") {
      const run = runLength(s, i);
      const end = open.has("`" + run) ? -1 : codeEnd(s, i + run, run);
      if (end < 0) {
        open.add("`" + run);
        text += s.slice(i, i + run);
        i += run;
      } else {
        const code = s.slice(i + run, end).replace(/\n/g, " ");
        // Blanks only there to separate a backtick from the marks.
        push({ t: "code", v: code.length > 2 && code.startsWith(" ") && code.endsWith(" ") && code.trim() ? code.slice(1, -1) : code });
        i = end + run;
      }
    } else if ((c === "[" || (c === "!" && s[i + 1] === "[")) && (m = target(s, brackets.get(c === "[" ? i : i + 1)))) {
      const image = c === "!";
      const label = s.slice(i + (image ? 2 : 1), m.label);
      const url = image ? null : safeLink(m.url);
      if (url) push({ t: "link", url, c: label.trim() ? unlinked(inline(label, depth + 1)) : [{ t: "text", v: url }] });
      else {
        // An image is never loaded, and an address we do not open stays visible.
        for (const n of inline(label, depth + 1)) push(n);
        if (!image) text += ` (${m.url})`;
      }
      i = m.end;
    } else if ((c === "h" || c === "H") && !(i > 0 && WORD.test(s[i - 1])) && (m = at(ADDRESS, s, i))) {
      const raw = withoutPunctuation(m[0]);
      const url = safeLink(raw);
      if (url) push({ t: "link", url, c: unlinked([{ t: "text", v: raw }]) });
      else text += raw;
      i += raw.length;
    } else if (c === "*" || c === "_" || c === "~") {
      const found = emphasis(s, i, open);
      if (found) {
        push({ t: found.t, c: inline(s.slice(found.from, found.to), depth + 1) });
        i = found.end;
      } else {
        const run = runLength(s, i);
        text += s.slice(i, i + run);
        i += run;
      }
    } else {
      text += c;
      i++;
    }
  }
  if (text) out.push({ t: "text", v: text });
  return out;
}

function runLength(s: string, i: number): number {
  let n = i;
  while (s[n] === s[i]) n++;
  return n - i;
}

/** Where a run of exactly `run` backticks begins, from `i` on. */
function codeEnd(s: string, i: number, run: number): number {
  for (let p = s.indexOf("`", i); p >= 0; p = s.indexOf("`", p)) {
    const n = runLength(s, p);
    if (n === run) return p;
    p += n;
  }
  return -1;
}

/** For each `[` its `]`. */
function matching(s: string): Map<number, number> {
  const pairs = new Map<number, number>();
  const stack: number[] = [];
  for (let i = 0; i < s.length; i++) {
    if (s[i] === "\\") i++;
    else if (s[i] === "[") stack.push(i);
    else if (s[i] === "]" && stack.length) pairs.set(stack.pop()!, i);
  }
  return pairs;
}

function target(s: string, close: number | undefined): { label: number; url: string; end: number } | null {
  if (close === undefined || s[close + 1] !== "(") return null;
  const m = at(TARGET, s, close + 1);
  return m && { label: close, url: m[1] ?? m[2], end: close + 1 + m[0].length };
}

/** Marks that turn the direction of the text after them. */
const DIRECTION = /[\u202a-\u202e\u2066-\u2069]/g;

/** The text of a link: an address in it is not another link, and it reads as written. */
function unlinked(nodes: Inline[]): Inline[] {
  return nodes.flatMap((n): Inline[] => (n.t === "link" ? unlinked(n.c) : "c" in n ? [{ ...n, c: unlinked(n.c) }] : "v" in n ? [{ ...n, v: n.v.replace(DIRECTION, "") }] : [n]));
}

/** The end of a sentence is not part of the address, nor is a bracket around it. */
function withoutPunctuation(url: string): string {
  let end = url.length;
  let extra = 0;
  for (const c of url) extra += c === ")" ? 1 : c === "(" ? -1 : 0;
  for (; end > 0; end--) {
    const c = url[end - 1];
    if (c === ")" && extra > 0) extra--;
    else if (!".,;:!?'*_~]".includes(c)) break;
  }
  return url.slice(0, end);
}

type Emphasis = { t: "strong" | "em" | "del"; from: number; to: number; end: number };

function emphasis(s: string, i: number, open: Set<string>): Emphasis | null {
  const c = s[i];
  // `snake_case` is a word.
  if (c === "_" && i > 0 && WORD.test(s[i - 1])) return null;
  for (const n of [2, 1]) {
    const mark = c.repeat(n);
    const from = i + n;
    if ((c === "~" && n === 1) || !s.startsWith(mark, i) || from >= s.length || /\s/.test(s[from]) || open.has(mark)) continue;
    const to = emphasisEnd(s, from, mark);
    if (to >= 0) return { t: c === "~" ? "del" : n === 2 ? "strong" : "em", from, to, end: to + n };
    open.add(mark);
  }
  return null;
}

function emphasisEnd(s: string, from: number, mark: string): number {
  for (let p = s.indexOf(mark, from); p >= 0; ) {
    const run = runLength(s, p);
    const after = p + run;
    const fits = p > from && !/\s/.test(s[p - 1]) && s[p - 1] !== "\\" && !(mark[0] === "_" && after < s.length && WORD.test(s[after]));
    // `***both***`: the inner mark ends first. A single one is not half of a double.
    if (fits && (mark.length === 2 ? run >= 2 : run % 2 === 1)) return after - mark.length;
    p = s.indexOf(mark, after);
  }
  return -1;
}
