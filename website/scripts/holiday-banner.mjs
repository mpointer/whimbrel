// New Year banner at the top of the home page in every language (Mike, 2026-12-28; it said
// "Happy holidays" from 17 December), after the ones on futuremeanswered.com and maryjaneandme.me. The build always puts it in; the Worker
// (src/holiday.ts) takes it out of every page once HOLIDAY_BANNER_ENDS passes, so it goes away
// on its own without a deploy. After that delete this file, its two lines in build.mjs,
// src/holiday.ts and its use in src/app.ts, the "Holiday banner" block in site.css and
// test/holiday-banner.test.ts.
//
// A winter night, not any one holiday, in the site's own ink, cream and gold.

const WORDS = {
  en: ["New Year greeting", "Happy New Year from Whimbrel"],
  es: ["Saludo de Año Nuevo", "Feliz Año Nuevo de parte de Whimbrel"],
  fr: ["Vœux de bonne année", "Bonne année de la part de Whimbrel"],
  de: ["Neujahrsgruß", "Ein frohes neues Jahr wünscht Whimbrel"],
};

// x in percent, y and radius in px. Fixed, so every build is the same.
const STARS = [
  [3, 22, 1.6], [8, 48, 1.2], [13, 14, 1.2], [18, 40, 1.8], [24, 10, 1.2], [29, 46, 1.4], [35, 8, 1.2],
  [44, 44, 1.2], [52, 6, 1.3], [58, 46, 1.1], [65, 8, 1.4], [71, 42, 1.2], [76, 14, 1.4],
  [81, 36, 1.8], [86, 10, 1.2], [91, 44, 1.4], [96, 20, 1.6],
];

// Fireworks, in px from the middle like the pines: the inner two sit under the greeting on a phone,
// the rest are off its screen. The site's gold and cream.
const BURSTS = [[-95, 52, 11, "#D9A441"], [74, 50, 10, "#EDE6D9"],
  [-470, 46, 16, "#EDE6D9"], [-360, 22, 12, "#D9A441"], [380, 20, 12, "#D9A441"], [480, 46, 16, "#EDE6D9"]];

const burst = ([x, y, r, color]) =>
  `<g transform="translate(${x} ${y})" stroke="${color}" stroke-width="2" stroke-linecap="round">` +
  Array.from({ length: 12 }, (_, i) => `<path d="M0 ${-r * 0.4}V${-r}" transform="rotate(${i * 30})"/>`).join("") + `</g>`;

// Pines in px from the middle, so they are the same size on a phone and a wide screen.
const PINES = [[-292, 84, 0.8, "#435036"], [-262, 90, 1.05, "#4F5B43"], [-168, 89, 0.72, "#4F5B43"], [-142, 90, 0.55, "#435036"],
  [186, 88, 0.62, "#435036"], [258, 90, 1, "#4F5B43"], [290, 86, 0.75, "#435036"]];

const pine = ([x, y, s, fill]) =>
  `<g transform="translate(${x} ${y}) scale(${s})"><rect x="-2" y="-6" width="4" height="8" fill="#2B231C"/>` +
  `<path d="M0-52 12-30H6L17-14H9L22-4H-22L-9-14h-8L-6-30h-6Z" fill="${fill}"/>` +
  `<path d="M0-52 6-41q-6 4-12 0ZM6-30l6 8.5q-12 5-24 0L-6-30q6 3 12 0Z" fill="#EDE6D9" opacity=".9"/></g>`;

const SCENE =
  `<svg aria-hidden="true" focusable="false">` +
  STARS.map(([x, y, r]) => `<circle cx="${x}%" cy="${y}" r="${r}" fill="#EDE6D9" opacity=".7"/>`).join("") +
  `<svg viewBox="0 0 1200 96" preserveAspectRatio="none" width="100%" height="96"><path d="M0 74Q160 50 330 71T680 76 960 66 1200 72V96H0Z" fill="#3A322B"/></svg>` +
  `<svg x="50%" overflow="visible">` + BURSTS.map(burst).join("") + PINES.map(pine).join("") +
  `<g transform="translate(128 62)"><path d="M28-5v-11h6v15Z" fill="#2B231C"/><rect x="4" y="3" width="36" height="28" fill="#2B231C"/>` +
  `<path d="M-2 5 22-13 46 5Z" fill="#EDE6D9"/><rect x="10" y="9" width="8" height="8" rx="1" fill="#D9A441"/>` +
  `<rect x="26" y="9" width="8" height="20" rx="1" fill="#D9A441"/></g></svg>` +
  `<svg viewBox="0 0 1200 96" preserveAspectRatio="none" width="100%" height="96"><path d="M0 86Q200 72 420 84T820 85 1200 80V96H0Z" fill="#EFE7D6"/></svg>` +
  `</svg>`;

/** The banner for a home page ("/", "/es/", "/fr/", "/de/"); empty for every other page. */
export function holidayBanner(route, locale) {
  if (route !== (locale ? `/${locale}/` : "/")) return "";
  const [label, greeting] = WORDS[locale ?? "en"];
  return `<aside class="holiday-banner" data-holiday-banner aria-label="${label}">${SCENE}<p>${greeting}</p></aside>\n`;
}
