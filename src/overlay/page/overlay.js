"use strict";

// ?theme=fill picks a theme, ?scale=1.5 makes everything larger, ?bar=0 hides the progress, and ?hide=30 hides
// the card after 30 s of the same song (0: never). ?lyrics=1 shows the line being sung, ?lyrics=0 does not, and
// ?show=lyrics shows nothing else.
const query = new URLSearchParams(location.search);
const scale = Math.min(4, Math.max(0.4, parseFloat(query.get("scale")) || 1));
const hideAfter = (parseFloat(query.get("hide")) || 0) * 1000;
const hasOnlyLyrics = query.get("show") === "lyrics";

const ASK_EVERY = 1000;
const DRAW_EVERY = 250;
/** So long after a new song came without its cover, it is asked for every 250 ms. */
const COVER_PATIENCE = 3000;
/** An answer that takes longer is given up. The card goes when none came for so long. */
const PATIENCE = 3000;
/** An answer waits so long for its covers and its theme, then the card does without them. */
const FILE_PATIENCE = 1000;
const FILE_RETRY_AFTER = 5000;
/** The next line shows so many seconds before it is sung. */
const NEXT_LINE_EARLY = 5;
/** A picture without an address gets a frame from the browser, a transparent one does not. */
const NO_PICTURE = "data:image/gif;base64,R0lGODlhAQABAIAAAAAAAP///yH5BAEAAAAALAAAAAABAAEAAAIBRAA7";
/** White has a contrast of 6 on a ground of this luminance, and still 4.5 at an opacity of 80 %. */
const BLUR_LIGHT = 0.125;
/** Letters of Hebrew, Arabic and their neighbours, and all other letters. */
const RIGHT_TO_LEFT = /[\u0590-\u08ff\ufb1d-\ufdff\ufe70-\ufefc]/;
const LEFT_TO_RIGHT = /[^\P{L}\u0590-\u08ff\ufb1d-\ufdff\ufe70-\ufefc]/u;
const COLORS = ["dark", "deep", "mid", "light", "soft", "mute"];

const root = document.documentElement;
const states = document.body.classList;
const part = name => document.querySelector(`.${name}`);
const sleep = time => new Promise(done => setTimeout(done, time));

/** The answer in the card and when it came, and when the last one came that could be used. */
let told = null;
let toldAt = 0;
let heard = 0;
/** Whether the place is that of the answer before: Oxytide says `playing` while the music is loading too. */
let isStanding = false;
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
/** The lyrics of the song in the card with their address, and whether some are on their way. */
let lyrics = null;
let isLoadingLyrics = false;
/** The line in the page, null for none. Undefined: it has to be put there again. */
let line;
/** The next line in the page, and the lyrics that both are from. */
let nextLine = null;
let linesOf = null;
/** The timer for the next word or line. */
let nextWord = 0;

async function ask() {
  const wanted = [];
  if (query.get("theme")) wanted.push(`theme=${encodeURIComponent(query.get("theme"))}`);
  if (!hasOnlyLyrics && setting("--wave-bars", 0) > 0) wanted.push("wave=1");
  const withLyrics = hasOnlyLyrics ? "1" : query.get("lyrics");
  if (withLyrics === "0" || withLyrics === "1") wanted.push(`lyrics=${withLyrics}`);
  return getJson(`/overlay.json?${wanted.join("&")}`);
}

/** The answer of Oxytide, or null if it is late, broken or a refusal. */
async function getJson(address) {
  const late = new AbortController();
  const timer = setTimeout(() => late.abort(), PATIENCE);
  try {
    const answer = await fetch(address, { cache: "no-store", signal: late.signal });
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

/** A number that the theme sets on the card or another part. */
function setting(name, otherwise, of = "card") {
  const value = parseFloat(getComputedStyle(part(of)).getPropertyValue(name));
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

/** Makes a text smaller, down to `least`, wraps it to `lines` and cuts it off, as far as it takes. `put` fills the
    box with one or more `<span>` for the text or its beginning. */
function fit(box, text, put, { least, lines, wrapsFirst }) {
  const measure = () =>
    [...box.children].flatMap(span => {
      const range = document.createRange();
      range.selectNodeContents(span);
      return [...range.getClientRects()];
    });
  box.style.cssText = "text-overflow: clip";
  put(text);
  const first = box.firstElementChild;
  first.style.display = "block";
  const room = first.getBoundingClientRect().width + 0.01;
  first.style.display = "";
  const isTooWide = () => {
    const found = measure();
    return Math.max(...found.map(each => each.right)) - Math.min(...found.map(each => each.left)) > room;
  };
  const isTooHigh = () => new Set(measure().map(each => Math.round(each.top))).size > lines;
  if (wrapsFirst) box.style.whiteSpace = "normal";
  const isTooLarge = wrapsFirst ? isTooHigh : isTooWide;
  let size = parseFloat(getComputedStyle(box).fontSize);
  while (size > least && isTooLarge()) {
    size = Math.max(least, size - 0.5);
    box.style.fontSize = `${size}px`;
  }
  if (wrapsFirst || (lines > 1 && isTooWide())) {
    box.style.whiteSpace = "normal";
    if (isTooHigh()) {
      const letters = [...new Intl.Segmenter().segment(text)].map(letter => letter.segment);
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

function fitTitle() {
  if (!song) return;
  const box = part("title");
  const put = text => (box.firstElementChild.textContent = text);
  fit(box, song.title, put, { least: setting("--title-min", Infinity), lines: setting("--title-lines", 1) });
}

/** Puts `line` into the page, each word in a `<span>` of its own, without any motion that is on its way. */
function putLine() {
  const card = part("card").getBoundingClientRect();
  // not innerHeight: before Chromium 128 it counts other points than the card with ?scale
  const end = document.body.getBoundingClientRect().bottom;
  states.toggle("card-at-top", card.height > 0 && card.top < end - card.bottom);
  const box = part("line");
  box.style.animation = "";
  document.querySelector(".leaving")?.remove();
  const put = text => {
    const words = text.split(" ").map(word => {
      const span = document.createElement("span");
      span.textContent = word;
      return span;
    });
    box.replaceChildren(...words.flatMap((word, i) => (i > 0 ? [" ", word] : [word])));
  };
  if (!line) box.replaceChildren();
  else fit(box, line.text, put, { least: setting("--line-min", Infinity, "lyrics"), lines: setting("--line-lines", 2, "lyrics"), wrapsFirst: true });
  const isFromRight = RIGHT_TO_LEFT.test(box.textContent);
  box.classList.toggle("from-right", isFromRight);
  // A copy on its own would order the letters of both directions in another way.
  if ((isFromRight && LEFT_TO_RIGHT.test(box.textContent)) || isDistorted(box)) return;
  const isWhole = word => word.getClientRects().length === 1;
  const whole = [...box.children].find(isWhole);
  if (whole) placeCopies(box, whole);
  // Each is measured after the copy before it: all at once, Chromium would kern some words anew and move them.
  for (const word of box.children) if (isWhole(word)) word.dataset.text = word.textContent;
}

/** The points inside `box` in one of `getBoundingClientRect`, which counts the scale of the page and of the theme. */
function pointSize(box) {
  return parseFloat(getComputedStyle(box).width) / box.getBoundingClientRect().width;
}

/** Whether a theme turns `box` or scales it unevenly: no rectangle tells then where something is in it. */
function isDistorted(box) {
  const height = parseFloat(getComputedStyle(box).height) / box.getBoundingClientRect().height;
  return Math.abs(height / pointSize(box) - 1) > 0.01;
}

/** Tells base.css where the letters are in a word, whatever padding, line height and fonts the theme has. */
function placeCopies(box, word) {
  const range = document.createRange();
  range.selectNodeContents(word);
  const letters = range.getBoundingClientRect();
  const around = word.getBoundingClientRect();
  const { borderTopWidth, borderLeftWidth } = getComputedStyle(word);
  const unit = pointSize(box);
  // a little more each, as the browser rounds down and could move the letters by a whole pixel
  const sizes = {
    "--copy-top": (letters.top - around.top) * unit - parseFloat(borderTopWidth),
    "--copy-left": (letters.left - around.left) * unit - parseFloat(borderLeftWidth),
    "--copy-height": letters.height * unit,
  };
  for (const [name, size] of Object.entries(sizes)) box.style.setProperty(name, `${size + 0.004}px`);
}

/** Runs a motion of base.css, then calls `end`: at once if motion is switched off. It stands in the `style`, where
    it wins over an animation of the theme, but not over `animation: none !important`. */
function move(element, motion, end = () => {}) {
  element.style.animation = "";
  element.getAnimations(); // or the same motion would go on instead of starting again
  // That of the theme goes on below it, or it would start anew afterwards. The leaving line has none.
  const ofTheme = element.matches(".leaving") ? "" : getComputedStyle(element).animation;
  element.style.animation = `${ofTheme || "none"}, var(--${motion})`;
  const own = element.getAnimations().find(each => each.animationName === motion);
  element.motion = own;
  const stop = () => {
    if (element.motion !== own) return;
    element.style.animation = "";
    end();
  };
  Promise.resolve(own?.finished).then(stop, stop);
}

/** The middle of the first letter in `element`, null if it is not displayed. */
function firstLetter(element) {
  const range = document.createRange();
  const text = document.createTreeWalker(element, NodeFilter.SHOW_TEXT).nextNode();
  range.setStart(text, 0);
  range.setEnd(text, 1);
  const { left, top, width, height } = range.getBoundingClientRect();
  return height > 0 ? { x: left + width / 2, y: top + height / 2 } : null;
}

/** Puts another line into the page. It grows from its place as the next line if it stood there, and the old one
    leaves upwards. */
function changeLine(to) {
  const box = part("line");
  const next = part("next-line");
  const size = element => parseFloat(getComputedStyle(element).fontSize);
  const small = to && nextLine?.text === to.text ? firstLetter(next) : null;
  const old = box.cloneNode(true);
  // a line that is still growing leaves from where it is
  const { transform, opacity } = getComputedStyle(box);
  box.style.animation = "";
  const before = box.getBoundingClientRect();
  const unit = pointSize(box);
  const { width } = getComputedStyle(box);

  line = to;
  putLine();
  const after = box.getBoundingClientRect();
  const large = small && firstLetter(box);
  if (large) {
    const by = size(next) / size(box);
    const [x, y] = [small.x - after.left - by * (large.x - after.left), small.y - after.top - by * (large.y - after.top)];
    box.style.setProperty("--small", `translate(${x * unit}px, ${y * unit}px) scale(${by})`);
  }
  if (to) move(box, large ? "grow" : "appear");
  if (old.childElementCount === 0) return;
  old.classList.add("leaving");
  // a little wider, or rounding could wrap it anew
  Object.assign(old.style, { animation: "none", position: "absolute", top: 0, left: 0, width: `${parseFloat(width) + 0.02}px` });
  part("lyrics").append(old);
  const at = old.getBoundingClientRect();
  Object.assign(old.style, { top: `${(before.top - at.top) * unit}px`, left: `${(before.left - at.left) * unit}px`, transform, opacity });
  old.style.setProperty("--up", `${-(after.height || before.height) * unit}px`);
  move(old, to && !large ? "vanish" : "leave", () => old.remove());
}

/** Shows how far the song is in each word. */
function fillWords(time) {
  [...part("line").children].forEach((word, i) => {
    const { start, end } = line.words[i] ?? { start: line.start, end: line.start };
    if (start > time) {
      word.classList.remove("sung");
      return;
    }
    const isNew = !word.classList.contains("sung");
    if (isNew) {
      word.style.setProperty("--word-time", `${end - start}s`);
      word.classList.add("sung");
      word.fillings = word.getAnimations({ subtree: true });
      // an animation of the theme takes the place of the filling
      if (!word.fillings.some(filling => filling.animationName === "wait")) delete word.dataset.text;
    }
    for (const filling of word.fillings) {
      const place = (time - start) * 1000;
      if (place >= filling.effect.getComputedTiming().endTime) {
        if (filling.playState !== "finished") filling.finish();
        continue;
      }
      const isPaused = filling.playState === "paused";
      const isHidden = !states.contains("shown");
      if (isHidden && isPaused) continue;
      if (isHidden || !isRunning()) filling.pause();
      else if (isPaused) filling.play();
      // After `play`, which can start again from 0. Between two pictures the clock of an animation stands still.
      if (isNew || isPaused || Math.abs(filling.currentTime - place) > 100) filling.currentTime = place;
    }
  });
}

/** Fetches the lyrics that were told last, if they are not here. The card does not wait for them. */
async function loadLyrics() {
  const address = told.lyrics;
  if (!address || lyrics?.address === address || isLoadingLyrics) return;
  isLoadingLyrics = true;
  const answer = await getJson(address);
  isLoadingLyrics = false;
  if (told.lyrics !== address) return loadLyrics();
  if (!answer || song?.id !== answer.id) return;
  lyrics = { address, ...answer };
  draw();
}

/** Shows the line of this moment of the song and the next one. Returns the seconds until something changes. */
function drawLyrics(place) {
  const lines = lyrics?.lines ?? [];
  const time = place + (lyrics?.offset ?? 0);
  const at = lines.findLastIndex(each => each.start <= time);
  const sung = lines[at]?.text ? lines[at] : null;
  const next = lines.find((each, i) => i > at && each.text);
  const isNextDue = Boolean(next) && next.start - time <= NEXT_LINE_EARLY;
  const isThere = Boolean(sung) || isNextDue;
  const isSeen = states.contains("shown") && states.contains("has-lyrics");
  states.toggle("has-lyrics", isThere);
  // In a break the last line stays in the page while it fades out.
  if (isThere || !lyrics) {
    // Better lyrics for the same song can have the same line.
    const isOther = (was, now) => was !== now && (linesOf === lyrics || was?.text !== now?.text);
    const moves = isSeen && lyrics;
    if (moves && line !== undefined && isOther(line, sung)) {
      changeLine(sung);
    } else if (line !== sung) {
      line = sung;
      putLine();
    }
    const due = isNextDue ? next : null;
    const nextBox = part("next-line");
    write("next-line", due?.text ?? "");
    if (isOther(nextLine, due)) {
      nextBox.style.animation = "";
      if (moves && due) move(nextBox, "rise");
    }
    nextLine = due;
    linesOf = lyrics;
    fillWords(time);
  }
  const changes = [...(sung?.words.map(word => word.start) ?? []), lines[at + 1]?.start, next?.start - NEXT_LINE_EARLY];
  return Math.min(...changes.filter(change => change > time)) - time;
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
  // Two answers are at least 250 ms apart, in which the slowest music (half speed) gets further than this.
  isStanding = Boolean(track) && told?.track?.id === track.id && Math.abs(answer.position - told.position) <= 0.05;
  told = answer;
  toldAt = at;
  if (!answer.lyrics || song?.id !== track?.id) lyrics = null;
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
  if (newLook) line = undefined;
  draw();
  loadLyrics();
}

const isRunning = () => told.playing && !isStanding;

/** The seconds of the song that have played by `now`, or null without a song and when no answer came for too long. */
function placeAt(now) {
  if (!song || now - heard >= PATIENCE) return null;
  const place = Math.min(told.duration, told.position + (isRunning() ? (now - toldAt) / 1000 : 0));
  // An answer that was on its way for longer does not turn the clock back.
  if (place >= drawn || drawn - place >= 0.5) drawn = place;
  return drawn;
}

/** Draws the lyrics, and again when the next word or line begins. Without the card, which costs a recorder work
    each time it is drawn. */
function followLyrics() {
  clearTimeout(nextWord);
  const place = placeAt(performance.now());
  if (place === null) return;
  const change = drawLyrics(place) * 1000;
  if (isRunning() && place < told.duration && change < DRAW_EVERY) nextWord = setTimeout(followLyrics, Math.max(10, change));
}

function draw() {
  const now = performance.now();
  const place = placeAt(now);
  if (place !== null) {
    const length = told.duration;
    setVariable("--progress", `${(length > 0 ? (place / length) * 100 : 0).toFixed(2)}%`);
    write("position", length > 0 ? clock(place) : "");
    if (told.playing) played += Math.min(1, (now - playedAt) / 1000);
    setVariable("--played", played.toFixed(2));
  }
  followLyrics();
  playedAt = now;
  const isOver = hideAfter > 0 && now - songSince > hideAfter;
  const wasShown = states.contains("shown");
  // The words rest while nobody sees them.
  if (states.toggle("shown", Boolean(place !== null && sheet && told.playing) && !isOver) !== wasShown) followLyrics();
}

/** Fits the texts again when what they are measured with has changed. */
function refit() {
  fitTitle();
  line = undefined;
  draw();
}

/** Tells the theme how large the card is, in points of the page, also with `?scale`. */
function measureCard([{ borderBoxSize }]) {
  const [{ inlineSize, blockSize }] = borderBoxSize;
  for (const [name, size] of [["--card-width", inlineSize], ["--card-height", blockSize]]) setVariable(name, size > 0 ? `${size}px` : "");
  line = undefined;
  draw();
}

async function run() {
  root.style.zoom = scale;
  states.toggle("only-lyrics", hasOnlyLyrics);
  if (query.get("bar") === "0") part("progress").style.setProperty("display", "none", "important");
  const fonts = ["400 16px Onest", "600 16px Onest", "700 16px Onest", "700 16px Unbounded"];
  await Promise.race([Promise.allSettled(fonts.map(font => document.fonts.load(font))), sleep(PATIENCE)]);
  document.fonts.addEventListener("loadingdone", refit);
  addEventListener("resize", refit);
  new ResizeObserver(measureCard).observe(part("card"));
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
