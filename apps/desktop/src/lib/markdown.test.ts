import { render } from "svelte/server";
import { describe, expect, it } from "vitest";
import Markdown from "./Markdown.svelte";
import { inline, parseMarkdown, safeLink, type Block, type Inline } from "./markdown";

/** Svelte's own markers, exactly: any other comment came from the text and has to show up. */
const MARKERS = ["<!---->", "<!--]-->", "<!--[-->", "<!--[!-->", "<!--[-1-->", ...Array.from({ length: 10 }, (_, i) => `<!--[${i}-->`)];

/** What the chat shows, as HTML without Svelte's markers and classes. */
function html(text: string): string {
  const body = MARKERS.reduce((s, m) => s.split(m).join(""), render(Markdown, { props: { text, onLink: () => {} } }).body);
  return body
    .replace(/ class="[^"]*"/g, "")
    .replace(/>\s+</g, "><")
    .trim();
}

const plain = (nodes: Inline[]): string => nodes.map((n) => (n.t === "br" ? "\n" : "v" in n ? n.v : plain(n.c))).join("");
const only = <T extends Block["t"]>(text: string, t: T) => {
  const all = parseMarkdown(text);
  expect(all.map((b) => b.t)).toEqual([t]);
  return all[0] as Extract<Block, { t: T }>;
};
const links = (text: string): string[] => {
  const of = (n: Inline[]): string[] => n.flatMap((x) => (x.t === "link" ? [x.url] : "c" in x ? of(x.c) : []));
  return parseMarkdown(text).flatMap((b) => (b.t === "p" ? of(b.c) : []));
};

describe("tables", () => {
  it("become a table with aligned columns", () => {
    const b = only("| Was | Wann | h |\n|:---|:-:|--:|\n| **Zahnarzt** | Mo | 1 |\n| Einkauf | Di | 2 |", "table");
    expect(b.align).toEqual(["left", "center", "right"]);
    expect(b.head.map(plain)).toEqual(["Was", "Wann", "h"]);
    expect(b.rows.map((r) => r.map(plain))).toEqual([["Zahnarzt", "Mo", "1"], ["Einkauf", "Di", "2"]]);
    expect(b.rows[0][0]).toEqual([{ t: "strong", c: [{ t: "text", v: "Zahnarzt" }] }]);
  });

  it("need no outer borders, and may follow a sentence at once", () => {
    const [p, table, after] = parseMarkdown("Your week:\nWhat | When\n--- | ---\nDentist | Mon\n\nAll right?");
    expect([p.t, table.t, after.t]).toEqual(["p", "table", "p"]);
  });

  it("keep an escaped bar, a line break and a missing cell", () => {
    const b = only("| a | b |\n|---|---|\n| x \\| y | 1<br>2 |\n| alone |", "table");
    expect(b.rows.map((r) => r.map(plain))).toEqual([["x | y", "1\n2"], ["alone"]]);
  });

  it("are not made of any line with a bar", () => {
    expect(plain(only("mon | tue\nwed | thu", "p").c)).toBe("mon | tue\nwed | thu");
    expect(parseMarkdown("a | b\n---").map((b) => b.t)).toEqual(["p", "hr"]);
    expect(parseMarkdown("| a | b |\n|---|").map((b) => b.t)).toEqual(["p"]);
  });

  it("are rendered so that the keyboard can scroll them", () => {
    const out = html("| a |\n|--:|\n| 1 |");
    expect(out).toContain('tabindex="0" role="region"');
    expect(out).toMatch(/<th scope="col" style="text-align: right;?">a<\/th>/);
    expect(out).toMatch(/<td style="text-align: right;?">1<\/td>/);
  });
});

describe("lists", () => {
  it("nest, keep their paragraphs and end before the next text", () => {
    const [list, after] = parseMarkdown("- a\n  - b\n    - c\n- d\n\n  more\nEnd");
    expect(after).toEqual({ t: "p", c: [{ t: "text", v: "End" }] });
    if (list.t !== "list") throw new Error(list.t);
    expect(list.items.map((i) => i.c.map((b) => b.t))).toEqual([["p", "list"], ["p", "p"]]);
  });

  it("keep numbers as written: they may be dates", () => {
    expect(only("29. December: dentist\n2. January: holiday", "list").items.map((i) => i.value)).toEqual([29, 2]);
    // Two things on one day must not become two days.
    expect(only("30. December: a\n30. December: b", "list").items.map((i) => i.value)).toEqual([30, 30]);
    expect(only("1. January: a\n\n1. January: b", "list").items.map((i) => i.value)).toEqual([1, 1]);
    expect(html("29. December")).toContain('<li value="29">');
  });

  it("show check boxes, and leave Kaboome's counters alone", () => {
    const items = only("- [ ] open\n- [x] done\n- [0/8] water", "list").items;
    expect(items.map((i) => i.checked)).toEqual([false, true, null]);
    expect(html("- [0/8] water")).toContain("[0/8] water");
  });

  it("are not made of dates, numbers and dashes in a text", () => {
    for (const text of ["2026-12-30 at 9", "2026.", "-5 degrees", "3.5 hours", "*"]) expect(only(text, "p").t).toBe("p");
  });
});

describe("blocks", () => {
  it("knows headings, rules, quotes and code", () => {
    expect(parseMarkdown("# A #\n## B\n---\n> q\n> r\n```js\nx < 1\n\n| a |\n```\n#tag").map((b) => b.t)).toEqual(["h", "h", "hr", "quote", "code", "p"]);
    expect(only("```\nopen to the end\n**x**", "code").v).toBe("open to the end\n**x**");
    expect(plain(only("# A #", "h").c)).toBe("A");
  });

  it("keeps line breaks", () => {
    expect(html("one\ntwo\r\nthree")).toBe("<div><p>one<br/>two<br/>three</p></div>");
  });
});

describe("text", () => {
  it("knows bold, italic, both, struck through and code", () => {
    const kinds = (s: string) => inline(s).map((n) => n.t);
    expect(kinds("**a** *b* __c__ _d_ ~~e~~ `f`")).toEqual(["strong", "text", "em", "text", "strong", "text", "em", "text", "del", "text", "code"]);
    expect(inline("***a***")).toEqual([{ t: "strong", c: [{ t: "em", c: [{ t: "text", v: "a" }] }] }]);
    expect(inline("**a *b* c**")).toEqual([{ t: "strong", c: [{ t: "text", v: "a " }, { t: "em", c: [{ t: "text", v: "b" }] }, { t: "text", v: " c" }] }]);
    expect(inline("`` a`b ``")).toEqual([{ t: "code", v: "a`b" }]);
  });

  it("leaves everything else as it is", () => {
    for (const s of ["2 * 3 * 4", "learned_facts_file", "**open", "a ~ b", "`open", "5 ** 2", "[0/8] x (y)", "a < b && c > d"]) expect(plain(inline(s))).toBe(s);
    expect(plain(inline("\\*not\\* \\[a\\](b)"))).toBe("*not* [a](b)");
  });
});

describe("links", () => {
  it("are offered for https only", () => {
    expect(links("[Site](https://example.org/a_(b)?x=1) and https://example.org/c_d_e.")).toEqual(["https://example.org/a_(b)?x=1", "https://example.org/c_d_e"]);
    expect(links("(see https://example.org/x) <https://example.org/y> **https://example.org/z**")).toEqual(["x", "y", "z"].map((p) => `https://example.org/${p}`));
    for (const bad of ["javascript:alert(1)", "JaVaScRiPt:alert(1)", "data:text/html,x", "http://example.org", "file:///etc/passwd", "kaboome://open/x", "duolingo://x", "//example.org", "https://google.com@example.org/", "https:example.org", "&#106;avascript:x"]) {
      expect(safeLink(bad), bad).toBeNull();
      expect(links(`[x](${bad}) [x](<${bad}>)`), bad).toEqual([]);
      expect(html(`[x](${bad})`)).not.toMatch(/role="link"|href/);
    }
  });

  it("never lead to this computer or into the local network", () => {
    const local = ["localhost:1234", "LOCALHOST", "localhost.", "app.localhost", "router", "nas.local", "x.lan", "x.internal", "x.home.arpa", "x.localdomain", "fritz.box", "nas.fritz.box", "speedport.ip"];
    const v4 = ["127.0.0.1", "127.1", "2130706433", "0x7f.0.0.1", "0177.0.0.1", "0.0.0.0", "10.1.2.3", "172.16.0.1", "172.31.255.255", "192.168.178.1", "169.254.169.254", "100.64.0.1", "224.0.0.1", "255.255.255.255", "１２７.0.0.1"];
    const v6 = ["[::1]", "[::]", "[::ffff:127.0.0.1]", "[fe80::1]", "[fc00::1]", "[fd12::1]", "[ff02::1]", "[2002:7f00:1::]", "[64:ff9b::7f00:1]"];
    for (const host of [...local, ...v4, ...v6]) {
      expect(safeLink(`https://${host}/x`), host).toBeNull();
      expect(links(`[x](https://${host}/x) https://${host}/x`), host).toEqual([]);
    }
    for (const host of ["example.org", "example.org.", "localhost.example.org", "local.de", "notfritz.box", "172.32.0.1", "100.128.0.1", "9.9.9.9", "[2620:fe::fe]"]) expect(safeLink(`https://${host}/`), host).not.toBeNull();
  });

  it("cannot be made to read backwards", () => {
    const label = (s: string) => parseMarkdown(s).flatMap((b) => (b.t === "p" ? b.c : [])).flatMap((n) => (n.t === "link" ? [plain(n.c)] : []));
    expect(label("https://example.org/\u202egnp.exe")).toEqual(["https://example.org/gnp.exe"]);
    expect(label("[a**\u2066b\u2069**\u202dc](https://example.org)")).toEqual(["abc"]);
  });

  it("say where they go, also when the label pretends something else", () => {
    expect(html("[https://bank.example](https://evil.example/?d=Dentist)")).toContain('title="https://evil.example/?d=Dentist"');
    expect(links("[https://bank.example](https://evil.example/)")).toEqual(["https://evil.example/"]);
    expect(safeLink("https://аpple.com/")).toBe("https://xn--pple-43d.com/");
  });

  it("show the address of one that is not opened", () => {
    expect(html("[Call](tel:123)")).toContain("Call (tel:123)");
  });

  it("are buttons, so nothing can navigate the app's window", () => {
    const out = html("[a](https://example.org) https://example.org");
    expect(out.match(/<button type="button" role="link"/g)).toHaveLength(2);
    expect(out).not.toContain("<a");
  });
});

describe("foreign text", () => {
  const evil = ["<script>alert(1)</script>", '<img src=x onerror="alert(1)">', "<svg/onload=alert(1)>", "</p></div><iframe src=//evil>", "<style>*{display:none}</style>", "<!-- x"];
  const places = (s: string) => [s, `# ${s}`, `- ${s}`, `> ${s}`, `**${s}**`, `\`${s}\``, "```" + `\n${s}\n` + "```", "```" + `${s}\n${s}`, `| ${s} |\n|---|\n| ${s} |`, `[${s}](https://example.org)`, `[x](https://example.org/${s})`, `![${s}](https://example.org/x.png)`];

  it("never becomes markup", () => {
    const known = /<\/?(div|p|ul|ol|li|strong|em|del|code|pre|blockquote|button|table|thead|tbody|tr|th|td|br|hr|span)(?=[\s/>]|$)/;
    for (const s of evil)
      for (const text of places(s)) {
        expect(html(text), text).not.toContain("<!--");
        const tags = html(text).match(/<[^\s>][^>]*/g) ?? [];
        for (const tag of tags) {
          expect(tag, text).toMatch(known);
          // Outside of quoted values, which cannot end early (checked by the next line).
          expect(tag.replace(/"[^"]*"/g, ""), text).not.toMatch(/\son\w+|src|href|"/);
        }
      }
  });

  it("stays readable", () => {
    expect(html("<script>alert(1)</script>")).toBe("<div><p>&lt;script>alert(1)&lt;/script></p></div>");
  });

  it("loads no image", () => {
    expect(html("![Map](https://evil.example/pixel.png?d=Dentist)")).toBe("<div><p>Map</p></div>");
  });
});

describe("hostile input", () => {
  const n = 40_000;
  it.each([
    ["marks", "*".repeat(n)],
    ["open marks", "**a ".repeat(n / 4)],
    ["mixed marks", "*_~~`".repeat(n / 5)],
    ["words with marks", "a_b*c ".repeat(n / 6)],
    ["brackets", "[".repeat(n)],
    ["open links", "[a](".repeat(n / 4)],
    ["open titles", '[a](b "'.repeat(n / 7)],
    ["backticks", Array.from({ length: 280 }, (_, i) => "`".repeat(i + 1)).join(" ")],
    ["quotes", ">".repeat(n)],
    ["nested lists", Array.from({ length: 250 }, (_, i) => "  ".repeat(i) + "- a").join("\n")],
    ["rules", "- ".repeat(n / 2) + "x"],
    ["hashes", "# " + "# ".repeat(n / 2) + "x"],
    ["blanks", "a" + " ".repeat(n) + "b"],
    ["wide table", "|a".repeat(n / 8) + "\n" + "|-".repeat(n / 8) + "\n" + "|\n".repeat(n / 8)],
    ["addresses", "https://a".repeat(n / 9)],
    ["address with brackets", "https://a/" + ")".repeat(n)],
  ])("%s: done quickly", (_, text) => {
    const start = performance.now();
    parseMarkdown(text);
    expect(performance.now() - start).toBeLessThan(1000);
  });

  it("nests only so deep", () => {
    expect(() => html(">".repeat(5000) + " x")).not.toThrow();
    expect(() => html("[".repeat(3000) + "a" + "](https://example.org)".repeat(3000))).not.toThrow();
  });
});
