// Version numbers in the `YYYY.M.D-N` date scheme, as release.mjs writes and
// compares them. Erasable TypeScript, so that Node runs it directly, and pure
// functions, so the unit tests need no git or files.

/** A three-part version: `2027.1.2-1`, `2026.11.0`, `0.5.0`. */
export interface Version {
  major: number;
  minor: number;
  patch: number;
  /** Prerelease identifiers, e.g. `["1"]` or `["rc", "1"]`. */
  pre: string[];
}

// The SemVer 2.0.0 grammar: numeric parts without leading zeros, an optional
// prerelease. `2027.1.2-1` is an ordinary SemVer pre-release version, so old
// releases (0.5.0, 0.4.1-beta.1, ...) and legacy calendar ones parse the same
// way.
const SEMVER =
  /^(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)(?:-((?:0|[1-9]\d*|\d*[a-zA-Z-][0-9a-zA-Z-]*)(?:\.(?:0|[1-9]\d*|\d*[a-zA-Z-][0-9a-zA-Z-]*))*))?$/;

/** The version `text` names, or null when it is not a valid version number. */
export function parseVersion(text: string): Version | null {
  const m = SEMVER.exec(text);
  return m && { major: +m[1], minor: +m[2], patch: +m[3], pre: m[4] ? m[4].split(".") : [] };
}

/**
 * The version as written: `2027.1.2-1`, `2026.11.0`, `2026.11.0-rc.1`. Month
 * and day keep no leading zero because the grammar above rejects one.
 */
export function formatVersion(v: Version): string {
  return `${v.major}.${v.minor}.${v.patch}${v.pre.length ? `-${v.pre.join(".")}` : ""}`;
}

/** Whether `v` is a date version `YYYY.M.D-N`: one numeric sequence part. */
function isDateVersion(v: Version): boolean {
  return v.pre.length === 1 && /^[1-9]\d*$/.test(v.pre[0]);
}

/**
 * `parseVersion` kept to the calendar schemes: the month must be 1-12. A date
 * version (`YYYY.M.D-N`) also needs a day 1-31 and a release sequence starting
 * at 1; legacy `YYYY.M.N` releases and `-rc.M` tags stay accepted.
 */
export function parseCalver(text: string): Version | null {
  const v = parseVersion(text);
  if (!v || v.minor < 1 || v.minor > 12) return null;
  if (isDateVersion(v) && (v.patch < 1 || v.patch > 31)) return null;
  if (v.pre.length === 1 && /^\d+$/.test(v.pre[0]) && !isDateVersion(v)) return null;
  return v;
}

/** SemVer precedence (§11). */
export function compare(a: Version, b: Version): number {
  for (const key of ["major", "minor", "patch"] as const) if (a[key] !== b[key]) return a[key] - b[key];
  // A version without a prerelease ranks above its prereleases.
  if (!a.pre.length || !b.pre.length) return b.pre.length - a.pre.length;
  for (let i = 0; i < Math.max(a.pre.length, b.pre.length); i++) {
    const [x, y] = [a.pre[i], b.pre[i]];
    if (x === y) continue;
    if (x === undefined) return -1;
    if (y === undefined) return 1;
    const [nx, ny] = [/^\d+$/.test(x), /^\d+$/.test(y)];
    if (nx && ny) return Number(x) - Number(y);
    if (nx !== ny) return nx ? -1 : 1;
    return x < y ? -1 : 1;
  }
  return 0;
}

function parseDate(today: string): [number, number, number] {
  const m = /^(\d{4})-(\d{2})-(\d{2})$/.exec(today);
  const month = m ? +m[2] : 0;
  const day = m ? +m[3] : 0;
  if (!m || month < 1 || month > 12 || day < 1 || day > 31) throw new Error(`YYYY-MM-DD 날짜가 아닙니다: ${today}`);
  return [+m[1], month, day];
}

function formatDate(year: number, month: number, day: number): string {
  return `${year}.${month}.${day}`;
}

function advanceDate([year, month, day]: [number, number, number]): [number, number, number] {
  const date = new Date(Date.UTC(year, month - 1, day));
  date.setUTCDate(date.getUTCDate() + 1);
  return [date.getUTCFullYear(), date.getUTCMonth() + 1, date.getUTCDate()];
}

/** The version's year and month as `YYYY-MM-DD` names them: `2026-01-05` is `2026.1`. */
export function monthOf(today: string): string {
  const [year, month] = parseDate(today);
  return `${year}.${month}`;
}

/** The version's date as `YYYY.M.D`: `2027-01-02` is `2027.1.2`. */
export function dayOf(today: string): string {
  const [year, month, day] = parseDate(today);
  return formatDate(year, month, day);
}

/**
 * The next stable release as of `today` (`YYYY-MM-DD`): the date `YYYY.M.D`
 * with the day's release sequence N one higher than the highest `-N` already
 * tagged, starting at 1. When the legacy `YYYY.M.N` version has the same
 * calendar date and ranks above `YYYY.M.D-1` (for example `2027.1.1`), the
 * next day is used so the new version still ranks higher for updates.
 */
export function nextStable(tags: string[], today: string): string {
  const versions = tags.map((tag) => parseVersion(tag.replace(/^v/, ""))).filter((v): v is Version => v !== null);
  const highest = versions.reduce<Version | null>((max, v) => (max === null || compare(v, max) > 0 ? v : max), null);
  let date = parseDate(today);
  for (let step = 0; step < 3660; step++) {
    const base = formatDate(...date);
    const released = versions
      .filter((v) => isDateVersion(v) && formatVersion({ ...v, pre: [] }) === base)
      .map((v) => +v.pre[0]);
    const sequence = (released.length ? Math.max(...released) : 0) + 1;
    const candidate = parseVersion(`${base}-${sequence}`);
    if (candidate && (highest === null || compare(candidate, highest) > 0)) return formatVersion(candidate);
    date = advanceDate(date);
  }
  throw new Error(`다음 날짜 버전을 계산하지 못했습니다: ${today}`);
}

/** The next release candidate before the next stable release. */
export function nextRc(tags: string[], today: string): string {
  const stable = parseVersion(nextStable(tags, today));
  if (!stable || !isDateVersion(stable)) throw new Error(`날짜 버전이 아닙니다: ${formatVersion(stable)}`);
  const base = formatVersion({ ...stable, pre: [] });
  const previous = Number(stable.pre[0]) - 1;
  const prefix = `${base}-${previous}.rc.`;
  const versions = tags.map((tag) => parseVersion(tag.replace(/^v/, ""))).filter((v): v is Version => v !== null);
  const candidates = versions
    .filter((v) => formatVersion({ ...v, pre: [] }) === base && v.pre.length === 3 && v.pre[0] === String(previous) && v.pre[1] === "rc")
    .map((v) => Number(v.pre[2]));
  return `${prefix}${(candidates.length ? Math.max(...candidates) : 0) + 1}`;
}
