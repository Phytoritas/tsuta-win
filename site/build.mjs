// Builds the page into site/dist. Node 20 or newer, no packages.
//
//   node site/build.mjs
//   node site/build.mjs --serve          builds and serves http://localhost:4173/tsuta-win/
//
// RELEASE_JSON may name a file that takes the place of site/data/release.json.

import { createHash } from "node:crypto";
import { existsSync } from "node:fs";
import { cp, mkdir, readFile, rm, writeFile } from "node:fs/promises";
import path from "node:path";
import { fileURLToPath } from "node:url";

const SITE = path.dirname(fileURLToPath(import.meta.url));
const DIST = path.join(SITE, "dist");
const ADDRESS = "https://phytoritas.github.io/tsuta-win/";
const REPOSITORY = "https://github.com/Phytoritas/tsuta-win";
const LATEST = REPOSITORY + "/releases/latest/download/";
const LANGUAGES = ["en", "ko"];

const read = (...parts) => readFile(path.join(SITE, ...parts), "utf8");
const json = async (...parts) => JSON.parse(await read(...parts));

// Text -------------------------------------------------------------------

const escape = (text) =>
  String(text).replace(/[&<>"]/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;" })[c]);

// [[Ctrl+G]] in the words becomes key caps.
const keys = (html) =>
  html.replace(/\[\[(.+?)\]\]/g, (_, combination) => {
    const caps = combination.split("+").map((key) => "<kbd>" + key + "</kbd>");
    return '<span class="keys">' + caps.join('<span class="plus">+</span>') + "</span>";
  });

const fill = (text, values) => text.replace(/\{(\w+)\}/g, (all, name) => values[name] ?? all);

// A small part of Mustache. {{name}} is escaped text, {{{name}}} is HTML,
// {{#name}}...{{/name}} repeats a list or shows a part when the value exists.
function render(template, ...scopes) {
  const look = (name) => {
    if (name === ".") return scopes[0];
    const [first, ...rest] = name.split(".");
    const scope = scopes.find((s) => s !== null && typeof s === "object" && first in s);
    if (!scope) throw new Error("The template asks for an unknown value " + name);
    return rest.reduce((value, part) => value?.[part], scope[first]);
  };
  const section = /\{\{([#^])([\w.]+)\}\}([\s\S]*?)\{\{\/\2\}\}/g;
  return template
    .replace(section, (_, kind, name, inner) => {
      const value = look(name);
      const empty = value === undefined || value === null || value === false || value.length === 0;
      if (kind === "^") return empty ? render(inner, ...scopes) : "";
      if (empty) return "";
      return (Array.isArray(value) ? value : [value]).map((item) => render(inner, item, ...scopes)).join("");
    })
    .replace(/\{\{\{([\w.]+)\}\}\}/g, (_, name) => look(name))
    .replace(/\{\{([\w.]+)\}\}/g, (_, name) => {
      const value = look(name);
      if (value === undefined) throw new Error("The template asks for an unknown value " + name);
      return keys(escape(value));
    });
}

// Pictures -----------------------------------------------------------------

const PHONE = "(max-width: 899px)";
const NIGHT = "(prefers-color-scheme: dark)";

// The dark sources carry their width condition in data-night, so that the
// switch of the page can turn them on and off.
function picture({ name, root, small, width, height, alt, priority }) {
  const file = (look, size = "") => root + "media/" + name(look) + size + ".webp";
  const source = (media, srcset, night) =>
    "<source media=\"" + media + "\" srcset=\"" + srcset + "\"" + (night === undefined ? "" : " data-night=\"" + night + "\"") + ">";
  return [
    "<picture>",
    small ? source(PHONE + " and " + NIGHT, file("dark", "-small"), PHONE) : "",
    source(NIGHT, file("dark"), "all"),
    small ? source(PHONE, file("light", "-small")) : "",
    '<img src="' + file("light") + '" width="' + width + '" height="' + height + '" alt="' + escape(alt) + '"',
    // Let the saved theme select its source before the browser fetches either look.
    ' loading="lazy"',
    priority ? ' fetchpriority="high"' : '',
    ' decoding="async">',
    "</picture>",
  ].join("");
}

const CLIPS = { columns: [1860, 960], read: [1860, 960], room: [1650, 960], groups: [1500, 960], search: [1650, 960] };

// The plate ------------------------------------------------------------------

const round = (value) => Math.round(value * 100) / 100;

// The figure is wider and higher than the window to leave room for the
// labels. All of its positions are percentages of the figure.
function anatomy(plate, words, W = 2220, H = 1289) {
  const { left, right, top, bottom } = plate.margins;
  const whole = { width: W * (1 + left + right), height: H * (1 + top + bottom) };
  const point = ([x, y]) => [round((x + left) * W), round((y + top) * H)];
  const marks = plate.marks.map((mark, index) => {
    const of = (value) => value[words.lang] ?? value;
    const line = of(mark.leader).map(point);
    const end = line.at(-1);
    const label = point(of(mark.label));
    const bracket = mark.bracket && of(mark.bracket).map(point);
    const [bx, by] = of(mark.badge);
    return {
      number: index + 1,
      text: words.labels[mark.name],
      side: mark.side,
      x: round((label[0] / whole.width) * 100),
      y: round((label[1] / whole.height) * 100),
      path: "M" + line.map((p) => p.join(" ")).join("L"),
      bracket: bracket ? "M" + bracket.map((p) => p.join(" ")).join("L") : null,
      dot: bracket ? null : { x: end[0], y: end[1] },
      badge: { x: round(bx * 100), y: round(by * 100) },
    };
  });
  return {
    marks,
    viewBox: "0 0 " + round(whole.width) + " " + round(whole.height),
    box: [
      "--image-ratio:" + H + "/" + W,
      "--ratio:" + round(whole.width) + "/" + round(whole.height),
      "--x:" + round(((left * W) / whole.width) * 100) + "%",
      "--y:" + round(((top * H) / whole.height) * 100) + "%",
      "--w:" + round((W / whole.width) * 100) + "%",
    ].join(";"),
  };
}

// Plate I uses the same two cutouts as the desktop. The targets supplied
// with the captures are in pixels, from the top left of the full desktop.
function desktop(scene, words) {
  const [x, y, w, h] = scene.sheet;
  const height = y + h;
  const placements = {
    leaf: ["top"], clock: ["top"], music: ["top", .18], clipboard: ["top", .59],
    weather: ["left", .65], volume: ["bottom"], notes: ["bottom"], plans: ["right", .7],
  };
  const marks = Object.entries(placements).map(([name, [side, level]]) => {
    const place = scene.marks[name];
    // The leaf stands elsewhere when the words before it are longer.
    const [px, py] = place[words.lang] ?? place;
    const badge = [px / scene.width, py / height];
    const [u, v] = badge;
    const label = {
      top: [level ?? u, -.06], bottom: [u, 1.07], left: [-.025, level], right: [1.025, level],
    }[side];
    const start = {
      top: [level ?? u, -.042], bottom: [u, 1.05], left: [-.014, level], right: [1.014, level],
    }[side];
    const leader = [start, badge];
    return { name, side, label, leader, badge };
  });
  return {
    ...anatomy({ margins: { left: .16, right: .16, top: .18, bottom: .18 }, marks }, words, scene.width, height),
    pane: "--left:" + x / scene.width * 100 + "%;--width:" + w / scene.width * 100 + "%;--height:" + height / scene.width * 100 + "%",
  };
}

function features(list, language, root) {
  return list.map((feature, index) => {
    const { clip } = feature;
    const [width, height] = feature.still ?? (clip.startsWith("win-") ? [1600, 1000] : CLIPS[clip]);
    return {
      note: null, formats: null, listenHere: clip === "win-sound", toolsHere: clip === "win-tools",
      figureClass: feature.still ? "still" : "clip", animated: !feature.still,
      ...feature, index, width, height, last: index === list.length - 1,
      poster: picture({
        name: (look) => "clips/" + clip + "-" + look + "-" + language,
        small: ["light", "dark"].every((look) => existsSync(path.join(SITE, "media", "clips", clip + "-" + look + "-" + language + "-small.webp"))),
        root, width, height, alt: feature.alt,
      }),
    };
  });
}

// Data ---------------------------------------------------------------------

function memoryCharts(data, words, release) {
  const labels = words.memory;
  const locale = words.locale.replace("_", "-");
  const number = new Intl.NumberFormat(locale, { maximumFractionDigits: 2 });
  const percent = new Intl.NumberFormat(locale, { style: "percent", maximumFractionDigits: 1 });
  const median = (values) => [...values].sort((a, b) => a - b)[Math.floor(values.length / 2)];
  const [version, candidate] = data.versions;
  const index = data.index;
  const peaks = index.trials.map((trials) => median(trials.map((row) => row.peakMiB)));
  const [before, after] = index.trials.map((trials) => number.format(median(trials.map((row) => row.saveMs)) / 1000));
  const chart = (task, values, time = null) => ({
    name: labels.tasks[task],
    time,
    runs: values.map((value, i) => ({
      who: "Tsuta " + data.versions[i], value: number.format(value), share: round(value / Math.max(...values) * 100),
    })),
  });
  return {
    ...labels,
    lead: fill(labels.lead, { files: number.format(index.files), version, candidate, reduction: percent.format(1 - peaks[1] / peaks[0]) }),
    status: release === version ? fill(labels.status, { version }) : null,
    measured: day(data.date, words.locale),
    machine: data.machine,
    method: fill(labels.method, { version }),
    index: fill(labels.index, { trials: index.trials[0].length }),
    isolated: fill(labels.isolated, { rounds: data.rounds }),
    repeat: fill(labels.repeat, {
      version: data.repeat.version,
      files: number.format(data.repeat.files),
      cycles: data.repeat.cycles,
    }),
    url: REPOSITORY + "/blob/main/site/data/memory.json",
    charts: [
      chart("index", peaks, fill(labels.time, { version, candidate, before, after })),
      ...data.components.map((row) => chart(row.task, row.peakBytes.map((bytes) => bytes / 2 ** 20))),
    ],
  };
}

function versionTable(data, words) {
  const labels = words.versions;
  const locale = words.locale.replace("_", "-");
  const number = new Intl.NumberFormat(locale);
  const percent = new Intl.NumberFormat(locale, { style: "percent", minimumFractionDigits: 1, maximumFractionDigits: 1 });
  // Three digits are enough, and whole numbers above that.
  const figure = (value) => new Intl.NumberFormat(locale,
    value >= 100 ? { maximumFractionDigits: 0 } : { maximumSignificantDigits: value < 1 ? 2 : 3 }).format(value);
  const [before, after] = data.versions;
  const [old, now] = data.live;
  const values = {
    before, after, entries: number.format(data.index.entries), added: number.format(data.index.added),
    liveBefore: old.version, beforeMinutes: old.minutes, beforePercent: percent.format(old.corePercent / 100),
    liveAfter: now.version, afterMinutes: now.minutes, afterPercent: percent.format(now.corePercent / 100),
  };
  return {
    ...Object.fromEntries(["title", "lead", "method", "scope", "index", "live"].map((key) => [key, fill(labels[key], values)])),
    task: labels.task, same: labels.same, source: labels.source, before, after,
    measured: day(data.date, words.locale),
    machine: data.machine,
    url: REPOSITORY + "/blob/main/site/data/versions.json",
    rows: data.rows.map((row) => ({
      name: fill(labels.tasks[row.case], values),
      old: figure(row.before) + " " + row.unit,
      now: figure(row.after) + " " + row.unit,
    })),
  };
}

function speeds(data, words) {
  const labels = words.speed;
  const locale = words.locale.replace("_", "-");
  const number = new Intl.NumberFormat(locale);
  const ms = new Intl.NumberFormat(locale, { minimumFractionDigits: 1, maximumFractionDigits: 1, roundingMode: "trunc" });
  const launch = (row) => ({
    name: labels.win.labels[row.case],
    cells: [row.windowsMs, row.tsutaMs].map((value) => ({
      value: ms.format(value),
      shorter: value === Math.min(row.windowsMs, row.tsutaMs) && ms.format(row.windowsMs) !== ms.format(row.tsutaMs),
    })),
  });
  const longest = Math.max(...data.tasks.flatMap((row) => [row.windowsMs, row.tsutaMs]));
  const bar = (kind, value) => ({
    kind, who: labels[kind], value: ms.format(value),
    share: round(value / longest * 100),
    seconds: round(value / longest * 1.8),
  });
  return {
    version: data.version,
    measured: day(data.date, words.locale),
    machine: data.machine[words.lang],
    method: fill(labels.method, { runs: data.trials }),
    again: fill(labels.again, { machines: data.others.length + 1 }),
    all: fill(labels.all, { machines: data.others.length + 1 }),
    url: REPOSITORY + "/blob/main/site/data/benchmarks.json",
    tools: REPOSITORY + "/blob/main/scripts/benchmark.ps1",
    launches: data.tools.map(launch),
    files: fill(labels.files, { files: number.format(data.files), bytes: number.format(data.bytesPerFile) }),
    shortcut: data.tasks.some((row) => row.case === "shortcut") ? labels.shortcut : null,
    operations: data.tasks.map((row) => ({
      name: labels.tasks[row.case],
      runs: [bar("trellis", row.tsutaMs), bar("explorer", row.windowsMs)],
    })),
    find: data.find ? fill(labels.find, {
      first: ms.format(data.find.firstMs),
      repeats: data.find.repeats,
      median: ms.format(data.find.repeatMs),
    }) : null,
  };
}

const day = (date, locale) =>
  new Intl.DateTimeFormat(locale.replace("_", "-"), { dateStyle: "long", timeZone: "UTC" }).format(new Date(date));

// Counted as Windows and GitHub count them.
const megabytes = (bytes) => (bytes ? (bytes / 2 ** 20).toFixed(1) + " MB" : null);

// Characters without a glyph fall back to a system font. Say so.
function uncovered(known, language, ...texts) {
  const covered = new Set(known);
  const missing = new Set(texts.flatMap((text) => [...text]).filter((c) => c > " " && !covered.has(c)));
  if (missing.size) console.warn("No glyph (" + language + ") for " + [...missing].join(" ") + ". Run python site/fonts.py.");
}

// ----------------------------------------------------------------------------

async function build() {
  await rm(DIST, { recursive: true, force: true });
  await mkdir(path.join(DIST, "ko"), { recursive: true });

  const [template, missing, style, script, first, known, plate, benchmarks, versions, memory, scene, plateTemplate, featureTemplate] = await Promise.all([
    read("src", "index.html"),
    read("src", "404.html"),
    read("src", "style.css"),
    read("src", "page.js"),
    read("src", "first.js"),
    json("src", "fonts", "characters.json"),
    json("src", "plate.json"),
    json("data", "benchmarks.json"),
    json("data", "versions.json"),
    json("data", "memory.json"),
    json("src", "scene.json"),
    read("src", "plate.html"),
    read("src", "features.html"),
  ]);
  const release = JSON.parse(await readFile(process.env.RELEASE_JSON || path.join(SITE, "data", "release.json"), "utf8"));
  const version = String(release.version).replace(/^v/, "");
  const words = Object.fromEntries(await Promise.all(LANGUAGES.map(async (l) => [l, await json("words", l + ".json")])));
  const stamp = createHash("sha256").update(style).update(script).digest("hex").slice(0, 8);

  const links = {
    setup: LATEST + "Tsuta-Win-Setup.exe",
    portable: LATEST + "Tsuta-Win-Portable.zip",
    checksums: LATEST + "SHA256SUMS.txt",
    repository: REPOSITORY,
    problems: REPOSITORY + "/issues",
    licence: REPOSITORY + "/blob/main/LICENSE",
    licences: REPOSITORY + "/blob/main/THIRD-PARTY-LICENSES.md",
  };

  for (const language of LANGUAGES) {
    const text = words[language];
    const root = language === "en" ? "" : "../";
    const layer = (name, width, height, alt = "", priority = false) => picture({ name, root, small: true, width, height, alt, priority });
    const bar = layer((look) => "bar-" + look + "-" + language, scene.bar[2], scene.bar[3], text.hero.bar, true);
    const sheet = layer((look) => "sheet-" + look + "-" + language, scene.sheet[2], scene.sheet[3], text.hero.alt, true);
    const guide = desktop(scene, { ...text.winPlate, lang: language });
    const view = {
      ...text,
      root,
      stamp,
      links,
      first: first.trim(),
      address: ADDRESS + (language === "en" ? "" : "ko/"),
      english: ADDRESS,
      korean: ADDRESS + "ko/",
      share: ADDRESS + "media/og.jpg",
      otherHref: language === "en" ? "ko/" : "../",
      below: fill(text.hero.below, { version }),
      help: REPOSITORY + "/blob/main/README" + (language === "ko" ? ".ko" : "") + ".md",
      desktop: {
        bar, sheet, width: scene.sheet[2] / scene.width * 100,
        back: layer((look) => "scene-" + look, scene.width, scene.height, "", true),
      },
      scene: {
        back: layer((look) => "back-" + look, 2560, 2300),
        window: layer((look) => "window-" + look + "-" + language, 2220, 1289, text.chapter.alt),
        front: layer((look) => "front-" + look, 2560, 2300),
      },
      plate: render(plateTemplate, {
        ...text.plate, lead: null, ...anatomy(plate, { ...text.plate, lang: language }),
        picture: layer((look) => "plate-" + look + "-" + language, 2220, 1289, text.plate.alt),
      }),
      winPlate: render(plateTemplate, {
        ...text.winPlate, ...guide,
        picture: '<div class="specimen" style="' + guide.pane + '">' + bar + sheet + '</div>',
      }),
      features: render(featureTemplate, { features: features(text.features, language, root), win: false }),
      winFeatures: render(featureTemplate, { features: features(text.winFeatures, language, root), win: true, listen: text.listen, root }),
      small: { ...text.small, list: text.small.list.map((thing) => ({ command: null, ...thing })) },
      speed: { ...text.speed, ...speeds(benchmarks, text) },
      versions: versionTable(versions, text),
      memory: memoryCharts(memory, text, version),
      release: {
        version: fill(text.download.version, { version }),
        date: release.date,
        day: release.date ? day(release.date, text.locale) : null,
        setup: megabytes(release.setupBytes),
        portable: megabytes(release.portableBytes),
      },
    };
    const page = render(template, view);
    await writeFile(path.join(DIST, language === "en" ? "" : "ko", "index.html"), page);
    uncovered(known.text, language, page.replace(/<(script|svg)[\s\S]*?<\/\1>|<[^>]*>|&\w+;/g, ""));
    const headings = [...page.matchAll(/<(h[1-3]|dt)\b[^>]*>([\s\S]*?)<\/\1>/g)].map((match) => match[2]);
    uncovered(known.headings, language + ", headings", headings.join("").replace(/<span>.*?<\/span>|<[^>]*>|&\w+;/g, ""));
  }

  await writeFile(path.join(DIST, "404.html"), render(missing, { stamp, first: first.trim(), english: words.en, korean: words.ko }));
  await writeFile(path.join(DIST, "style.css"), style);
  await writeFile(path.join(DIST, "page.js"), script);
  await writeFile(path.join(DIST, ".nojekyll"), "");
  await cp(path.join(SITE, "media"), path.join(DIST, "media"), { recursive: true });
  await cp(path.join(SITE, "src", "pictures"), path.join(DIST, "pictures"), { recursive: true });
  await cp(path.join(SITE, "src", "fonts"), path.join(DIST, "fonts"), {
    recursive: true,
    filter: (file) => !file.endsWith("characters.json"),
  });
  console.log("Built " + path.relative(process.cwd(), DIST) + " for version " + version);
}

// Local preview ---------------------------------------------------------------

async function serve(port) {
  const { createServer } = await import("node:http");
  const { createReadStream } = await import("node:fs");
  const { stat } = await import("node:fs/promises");
  const types = {
    ".html": "text/html; charset=utf-8", ".css": "text/css; charset=utf-8", ".js": "text/javascript; charset=utf-8",
    ".svg": "image/svg+xml", ".webp": "image/webp", ".png": "image/png", ".jpg": "image/jpeg", ".ico": "image/x-icon",
    ".mp4": "video/mp4", ".m4a": "audio/mp4", ".woff2": "font/woff2", ".txt": "text/plain; charset=utf-8",
  };
  const server = createServer(async (request, response) => {
    const address = decodeURIComponent(new URL(request.url, "http://localhost").pathname);
    let file = path.join(DIST, path.normalize(address.replace(/^\/tsuta-win(?=\/|$)/, "") || "/"));
    let info = file.startsWith(DIST) ? await stat(file).catch(() => null) : null;
    if (info?.isDirectory()) {
      file = path.join(file, "index.html");
      info = await stat(file).catch(() => null);
    }
    const status = info ? 200 : 404;
    if (!info) {
      file = path.join(DIST, "404.html");
      info = await stat(file);
    }
    const headers = { "Content-Type": types[path.extname(file)] ?? "application/octet-stream", "Accept-Ranges": "bytes" };
    const range = status === 200 && /^bytes=(\d+)-(\d*)$/.exec(request.headers.range ?? "");
    if (range) {
      const start = Number(range[1]);
      const end = Math.min(range[2] ? Number(range[2]) : Infinity, info.size - 1);
      response.writeHead(206, { ...headers, "Content-Range": "bytes " + start + "-" + end + "/" + info.size, "Content-Length": end - start + 1 });
      createReadStream(file, { start, end }).pipe(response);
    } else {
      response.writeHead(status, { ...headers, "Content-Length": info.size });
      createReadStream(file).pipe(response);
    }
  });
  server.listen(port, "127.0.0.1", () => console.log("http://localhost:" + port + "/tsuta-win/"));
}

await build();
if (process.argv.includes("--serve")) await serve(Number(process.env.PORT) || 4173);
