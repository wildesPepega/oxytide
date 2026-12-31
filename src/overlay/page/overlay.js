"use strict";

// ?theme=fill picks a theme, ?scale=1.5 makes everything larger, ?bar=0 hides the progress, and ?hide=30 hides
// the card after 30 s of the same song (0: never).
const query = new URLSearchParams(location.search);
const scale = Math.min(4, Math.max(0.4, parseFloat(query.get("scale")) || 1));
const hideAfter = (parseFloat(query.get("hide")) || 0) * 1000;

const ASK_EVERY = 1000;
const DRAW_EVERY = 250;
/** So long after a new song came without its cover, it is asked for every 250 ms. */
const COVER_PATIENCE = 3000;
/** An answer that takes longer is given up. The card goes when none came for so long. */
const PATIENCE = 3000;
/** An answer waits so long for its covers and its theme, then the card does without them. */
const FILE_PATIENCE = 1000;
const FILE_RETRY_AFTER = 5000;
/** A picture without an address gets a frame from the browser, a transparent one does not. */
const NO_PICTURE = "data:image/gif;base64,R0lGODlhAQABAIAAAAAAAP///yH5BAEAAAAALAAAAAABAAEAAAIBRAA7";
/** White has a contrast of 6 on a ground of this luminance, and still 4.5 at an opacity of 80 %. */
const BLUR_LIGHT = 0.125;
const COLORS = ["dark", "deep", "mid", "light", "soft", "mute"];

const root = document.documentElement;
const states = document.body.classList;
const part = name => document.querySelector(`.${name}`);
const sleep = time => new Promise(done => setTimeout(done, time));

/** The answer in the card and when it came, and when the last one came that could be used. */
let told = null;
let toldAt = 0;
let heard = 0;
/** The song in the card and since when, and the place that was drawn last. */
let song = null;
let songSince = 0;
let drawn = 0;
/** How long music has played here, in seconds, and when that was counted last. */
let played = 0;
let playedAt = 0;
/** The `<link>` of the theme, and how often it was not known which one to use. */
let sheet = null;
let unknown = 0;
let fallback = query.get("theme") || "waveform";
/** What is on its way or could not be loaded, by its place: the two covers and the theme. */
const files = {};
/** The addresses of the covers in the card: empty for none, null before the first answer. */
const covers = { track: null, next: null };
/** The song and the theme that the waveform in the card was made for. */
let wave = "";

async function ask() {
  const wanted = [];
  if (query.get("theme")) wanted.push(`theme=${encodeURIComponent(query.get("theme"))}`);
  if (setting("--wave-bars", 0) > 0) wanted.push("wave=1");
  const late = new AbortController();
  const timer = setTimeout(() => late.abort(), PATIENCE);
  try {
    const answer = await fetch(`/overlay.json?${wanted.join("&")}`, { cache: "no-store", signal: late.signal });
    return answer.ok ? await answer.json() : null;
  } catch {
    return null;
  } finally {
    clearTimeout(timer);
  }
}

function drop(place) {
  const file = files[place];
  if (!file) return;
  delete files[place];
  file.element.remove();
  if (file.element.src) file.element.src = NO_PICTURE;
}

/** The element for the file at `address`, or null as long as it has not loaded. One that is late can come with a
    later answer, which does not wait for it again. */
async function load(place, address, make) {
  const last = files[place];
  if (last?.address === address && !last.hasLoaded && performance.now() - last.since > FILE_RETRY_AFTER) {
    // Not again at once: the browser would join the new request to the old one, which it has not ended yet.
    drop(place);
    return null;
  }
  if (last?.address !== address) {
    drop(place);
    const element = make();
    const file = { address, element, since: performance.now(), hasLoaded: false, hasFailed: false };
    file.end = new Promise(done => {
      element.onload = () => done((file.hasLoaded = true));
      element.onerror = () => done((file.hasFailed = true));
    });
    files[place] = file;
  }
  const file = files[place];
  await Promise.race([file.end, sleep(file.since + FILE_PATIENCE - performance.now())]);
  if (!file.hasLoaded) return null;
  delete files[place];
  return file.element;
}

/** The stylesheet at `address`, not in use yet. It stands before the "Custom CSS" of OBS, which goes on top. */
function loadSheet(address) {
  return load("theme", address, () => {
    const link = document.createElement("link");
    link.rel = "stylesheet";
    link.media = "not all";
    link.href = address;
    (sheet || document.querySelector("link[rel=stylesheet]")).after(link);
    return link;
  });
}

/** The stylesheet to change to, if any. Without an address it is not known yet which one that is. */
async function newSheet(address) {
  if (address) {
    unknown = 0;
    return sheet?.getAttribute("href") === address ? null : loadSheet(address);
  }
  unknown += 1;
  if (sheet || unknown < 5) return null;
  const link = await loadSheet(`/theme/builtin:${encodeURIComponent(fallback)}.css`);
  if (link || !files.theme?.hasFailed || fallback === "waveform") return link;
  fallback = "waveform";
  return loadSheet("/theme/builtin:waveform.css");
}

function newImage(address) {
  const image = new Image();
  image.alt = "";
  image.decoding = "sync";
  image.src = address;
  return image;
}

/** The cover to change to, if any: an empty picture for a song without one. */
async function newCover(which, of) {
  // After a restart Oxytide has no covers at first, but the one of the same song can stay.
  if ((of?.cover ?? "") === covers[which]) return null;
  const image = of?.colors ? await load(which, of.cover, () => newImage(`/page/cover/${of.id}`)) : drop(which);
  if (image) return { address: of.cover, image };
  return covers[which] === "" ? null : { address: "", image: newImage(NO_PICTURE) };
}

function putCover(which, place, cover) {
  if (!cover) return;
  cover.image.className = place.className;
  place.replaceWith(cover.image);
  covers[which] = cover.address;
}

function setVariable(name, value) {
  if (root.style.getPropertyValue(name) !== value) root.style.setProperty(name, value);
}

/** Without a cover the colours of base.css are used. */
function setColors(which, start, colors) {
  if (covers[which] && !colors) return;
  for (const name of COLORS) setVariable(start + name, covers[which] ? colors[name] : "");
}

/** The brightness of a colour as WCAG counts it, from three values of 0 to 255. */
function luminance(rgb) {
  const [r, g, b] = [...rgb].map(value => (value / 255 <= 0.04045 ? value / 255 / 12.92 : ((value / 255 + 0.055) / 1.055) ** 2.4));
  return 0.2126 * r + 0.7152 * g + 0.0722 * b;
}

/** The cover as a small soft picture for a ground, nowhere brighter than `BLUR_LIGHT`. Throws in a sandboxed
    `<iframe>`, where a page may not read its own pictures. */
function blurred(image) {
  const size = 48;
  const canvas = document.createElement("canvas");
  canvas.width = canvas.height = size;
  const brush = canvas.getContext("2d", { willReadFrequently: true });
  brush.filter = "blur(4px) saturate(1.6)";
  // larger than the canvas, or the edges would fade out
  brush.drawImage(image, -12, -12, size + 24, size + 24);
  const picture = brush.getImageData(0, 0, size, size);
  const { data } = picture;
  const bright = [];
  for (let i = 0; i < data.length; i += 4) bright.push(luminance(data.subarray(i, i + 3)));
  const brightest = Math.max(...bright);
  bright.forEach((own, i) => {
    const wanted = BLUR_LIGHT * Math.sqrt(own / brightest);
    const by = own > 0 ? Math.min(4, (wanted / own) ** (1 / 2.2)) : 1;
    for (let part = i * 4; part < i * 4 + 3; part++) data[part] *= by;
  });
  brush.putImageData(picture, 0, 0);
  return `url("${canvas.toDataURL()}")`;
}

function write(name, text) {
  const place = part(name);
  if (place.textContent !== text) place.textContent = text;
}

/** A number that the theme sets on the card. */
function setting(name, otherwise) {
  const value = parseFloat(getComputedStyle(part("card")).getPropertyValue(name));
  return Number.isFinite(value) ? value : otherwise;
}

function clock(seconds) {
  const two = number => String(Math.floor(number)).padStart(2, "0");
  const minutes = Math.floor(seconds / 60);
  return minutes < 60 ? `${minutes}:${two(seconds % 60)}` : `${Math.floor(minutes / 60)}:${two(minutes % 60)}:${two(seconds % 60)}`;
}

function qualityText({ bits, rate }) {
  return [bits && `${bits}-bit`, rate && `${rate / 1000} kHz`].filter(Boolean).join(" / ");
}

/** The waveform as a picture: one bar of 0 to 100 for each step to the right. */
function setWave(heights) {
  const count = Math.min(240, Math.round(setting("--wave-bars", 0)));
  const width = Math.min(1, Math.max(0.05, setting("--wave-bar", 0.65)));
  const isThere = count > 0 && Array.isArray(heights) && heights.length > 0;
  states.toggle("has-wave", isThere);
  if (!isThere) {
    root.style.removeProperty("--wave");
    return;
  }
  let bars = "";
  for (let i = 0; i < count; i++) {
    const from = Math.floor((i * heights.length) / count);
    const to = Math.max(from + 1, Math.floor(((i + 1) * heights.length) / count));
    const height = Math.min(100, Math.max(6, ...heights.slice(from, to).map(value => Number(value) || 0)));
    bars += `M${i} ${(50 - height / 2).toFixed(1)}h${width}v${height.toFixed(1)}h-${width}z`;
  }
  const picture = `<svg viewBox="0 0 ${count} 100" preserveAspectRatio="none"><path d="${bars}"/></svg>`;
  // the parser and the serializer add the namespace, without which it is no picture
  const svg = new DOMParser().parseFromString(picture, "text/html").body.firstChild;
  const address = encodeURIComponent(new XMLSerializer().serializeToString(svg));
  root.style.setProperty("--wave", `url("data:image/svg+xml,${address}")`);
}

/** Makes the title smaller, wraps it and cuts it off, as far as the theme wants that. */
function fitTitle() {
  if (!song) return;
  const box = part("title");
  const text = box.firstElementChild;
  const least = setting("--title-min", Infinity);
  const lines = setting("--title-lines", 1);
  const put = title => (text.textContent = title);
  const measure = () => {
    const range = document.createRange();
    range.selectNodeContents(text);
    return range;
  };
  box.style.cssText = "text-overflow: clip";
  put(song.title);
  text.style.display = "block";
  const room = text.getBoundingClientRect().width + 0.01;
  text.style.display = "";
  const isTooWide = () => measure().getBoundingClientRect().width > room;
  let size = parseFloat(getComputedStyle(box).fontSize);
  while (size > least && isTooWide()) {
    size = Math.max(least, size - 0.5);
    box.style.fontSize = `${size}px`;
  }
  if (lines > 1 && isTooWide()) {
    box.style.whiteSpace = "normal";
    const isTooHigh = () => new Set([...measure().getClientRects()].map(line => Math.round(line.top))).size > lines;
    if (isTooHigh()) {
      const letters = [...new Intl.Segmenter().segment(song.title)].map(letter => letter.segment);
      const start = length => letters.slice(0, length).join("").trimEnd();
      let [fits, tooLong] = [0, letters.length];
      while (tooLong - fits > 1) {
        const middle = (fits + tooLong) >> 1;
        put(`${start(middle)}…`);
        if (isTooHigh()) tooLong = middle;
        else fits = middle;
      }
      const tooMuch = letters.slice(0, fits + 1).join("");
      const words = tooMuch.replace(/\s+\S*$/, "");
      put(`${words !== tooMuch && words.length > fits / 2 ? words : start(fits)}…`);
    }
  }
  box.style.textOverflow = "";
}

/** Puts an answer into the card, all of it at the same moment: whatever can fail comes before the first change. */
async function show(answer, at) {
  const { track, next } = answer;
  const texts = answer.active && {
    artist: track.artist,
    "next-title": next?.title ?? "",
    "next-artist": next?.artist ?? "",
    quality: qualityText(answer.quality ?? {}),
    duration: answer.duration > 0 ? clock(answer.duration) : "",
  };
  const [newLook, cover, nextCover] = await Promise.all([
    newSheet(answer.theme),
    track && newCover("track", track),
    track && newCover("next", next),
  ]);
  let blur = "";
  try {
    if (cover?.address) blur = blurred(cover.image);
  } catch {
    // the theme has its own ground without it
  }
  told = answer;
  toldAt = at;
  if (newLook) {
    newLook.media = "all";
    sheet?.remove();
    sheet = newLook;
  }
  if (!answer.active) {
    song = null;
  } else {
    const isNew = song?.id !== track.id;
    if (isNew) {
      songSince = at;
      drawn = 0;
    }
    const hasNewTitle = song?.title !== track.title;
    song = track;
    putCover("track", part("cover").firstElementChild, cover);
    putCover("next", part("next-cover"), nextCover);
    setColors("track", "--", track.colors);
    if (cover) setVariable("--blur", blur);
    if (next) setColors("next", "--next-", next.colors);
    else for (const name of COLORS) setVariable(`--next-${name}`, `var(--${name})`);
    for (const [name, text] of Object.entries(texts)) write(name, text);
    states.toggle("no-next", !next);
    states.toggle("no-quality", !texts.quality);
    const newWave = track.wave ? `${track.id} ${sheet?.href}` : "";
    if (newWave !== wave) {
      wave = newWave;
      setWave(track.wave);
    }
    if (newLook || hasNewTitle) fitTitle();
  }
  draw();
}

function draw() {
  const now = performance.now();
  const isHere = song && now - heard < PATIENCE;
  if (isHere) {
    const length = told.duration;
    let place = Math.min(length, told.position + (told.playing ? (now - toldAt) / 1000 : 0));
    // An answer that was on its way for longer does not turn the clock back.
    if (place < drawn && drawn - place < 0.5) place = drawn;
    drawn = place;
    setVariable("--progress", `${(length > 0 ? (place / length) * 100 : 0).toFixed(2)}%`);
    write("position", length > 0 ? clock(place) : "");
    if (told.playing) played += Math.min(1, (now - playedAt) / 1000);
    setVariable("--played", played.toFixed(2));
  }
  playedAt = now;
  const isOver = hideAfter > 0 && now - songSince > hideAfter;
  states.toggle("shown", Boolean(isHere && sheet && told.playing) && !isOver);
}

async function run() {
  root.style.zoom = scale;
  if (query.get("bar") === "0") part("progress").style.setProperty("display", "none", "important");
  const fonts = ["400 16px Onest", "600 16px Onest", "700 16px Onest", "700 16px Unbounded"];
  await Promise.race([Promise.allSettled(fonts.map(font => document.fonts.load(font))), sleep(PATIENCE)]);
  document.fonts.addEventListener("loadingdone", fitTitle);
  setInterval(draw, DRAW_EVERY);
  const logged = new Set();
  for (;;) {
    const start = performance.now();
    const before = heard;
    try {
      const answer = await ask();
      if (answer) await show(answer, (heard = performance.now()));
    } catch (error) {
      heard = before;
      if (!logged.has(String(error))) console.error(error);
      logged.add(String(error));
    }
    const isWithoutCover = song?.cover && !covers.track && start - songSince < COVER_PATIENCE;
    await sleep(isWithoutCover ? DRAW_EVERY : Math.max(DRAW_EVERY, ASK_EVERY - (performance.now() - start)));
  }
}

run();
