import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { existsSync } from "node:fs";
import { copyFile, mkdir, mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { basename, dirname, join, resolve } from "node:path";
import test from "node:test";
import { compare, dayOf, formatVersion, monthOf, nextRc, nextStable, parseCalver, parseVersion } from "../lib/version.ts";

const TODAY = "2027-01-02";

test("monthOf and dayOf name dates without leading zeros and reject other dates", () => {
  assert.equal(monthOf("2026-01-05"), "2026.1");
  assert.equal(monthOf("2026-11-20"), "2026.11");
  assert.equal(dayOf("2027-01-02"), "2027.1.2");
  assert.equal(dayOf("2027-12-31"), "2027.12.31");
  for (const bad of ["2026-13-01", "2026-00-10", "20261120", "2026.11.20"]) {
    assert.throws(() => monthOf(bad), bad);
  }
});

test("parseCalver takes date versions and legacy calendar versions, and rejects malformed dates", () => {
  assert.deepEqual(parseCalver("2027.1.2-1"), { major: 2027, minor: 1, patch: 2, pre: ["1"] });
  assert.deepEqual(parseCalver("2027.12.31-12"), { major: 2027, minor: 12, patch: 31, pre: ["12"] });
  assert.deepEqual(parseCalver("2026.11.0"), { major: 2026, minor: 11, patch: 0, pre: [] });
  assert.deepEqual(parseCalver("2026.1.0"), { major: 2026, minor: 1, patch: 0, pre: [] });
  assert.deepEqual(parseCalver("2026.11.0-rc.1"), { major: 2026, minor: 11, patch: 0, pre: ["rc", "1"] });
  for (const good of ["0.5.0", "1.2.3", "0.4.1-beta.1", "1.3.0-beta.2"]) {
    assert(parseVersion(good), good);
    assert(parseCalver(good), good);
  }
  // Months 1-12, days 1-31, no leading zeros, and a sequence starting at 1.
  for (const bad of [
    "2026.13.0",
    "2026.0.5",
    "2026.01.0",
    "2026.11",
    "2026.1120",
    "2027.01.02-1",
    "2027.1.2-01",
    "2027.1.2-0",
    "2027.1.0-1",
    "2027.1.32-1",
  ]) {
    assert.equal(parseCalver(bad), null, bad);
  }
});

test("formatVersion writes the version back the way it was read", () => {
  for (const text of ["2027.1.2-1", "2027.12.31-4", "2026.11.0", "2026.1.0", "2026.11.0-rc.1", "0.5.0"]) {
    assert.equal(formatVersion(parseVersion(text)), text);
  }
});

test("date versions rank by date and daily sequence, and still exceed legacy releases", () => {
  const v = (text) => parseVersion(text);
  assert(compare(v("0.5.0"), v("2026.11.0")) < 0);
  assert(compare(v("2026.11.0-rc.1"), v("2026.11.0")) < 0);
  assert(compare(v("2026.12.5"), v("2027.1.0")) < 0);
  assert(compare(v("2027.1.1"), v("2027.1.1-1")) > 0, "a legacy final ranks above its date-sequence sibling");
  assert(compare(v("2027.1.2-1"), v("2027.1.1")) > 0);
  assert(compare(v("2027.1.2-1"), v("2027.1.2-2")) < 0);
  assert(compare(v("2027.1.31-9"), v("2027.2.1-1")) < 0);
  assert(compare(v("2027.1.2-0.rc.1"), v("2027.1.2-1")) < 0);
  assert(compare(v("2027.1.2-1.rc.1"), v("2027.1.2-1")) > 0);
  assert(compare(v("2027.1.2-1.rc.1"), v("2027.1.2-2")) < 0);
  assert.equal(compare(v("2027.1.2-1"), v("2027.1.2-1")), 0);
});

test("nextStable uses today's date and daily sequence, skipping a legacy same-date collision", () => {
  assert.equal(nextStable([], TODAY), "2027.1.2-1");
  assert.equal(nextStable(["v2027.1.2-1"], TODAY), "2027.1.2-2");
  assert.equal(nextStable(["v2027.1.2-1", "v2027.1.2-2"], TODAY), "2027.1.2-3");
  assert.equal(nextStable(["v2027.1.2-0.rc.2"], TODAY), "2027.1.2-1");
  assert.equal(nextStable(["v2027.1.1-4"], TODAY), "2027.1.2-1");
  // A legacy YYYY.M.N final with today's date is higher than today's -1.
  assert.equal(nextStable(["v2027.1.1"], "2027-01-01"), "2027.1.2-1");
  assert.equal(nextStable(["v2027.1.1"], "2027-01-02"), "2027.1.2-1");
  assert.equal(nextStable(["v2027.1.5"], "2027-01-02"), "2027.1.6-1");
});

test("nextRc numbers the candidates before the next stable release", () => {
  assert.equal(nextRc([], TODAY), "2027.1.2-0.rc.1");
  assert.equal(nextRc(["v2027.1.2-0.rc.1"], TODAY), "2027.1.2-0.rc.2");
  assert.equal(nextRc(["v2027.1.2-0.rc.1", "v2027.1.2-0.rc.2"], TODAY), "2027.1.2-0.rc.3");
  assert.equal(nextRc(["v2027.1.2-1"], TODAY), "2027.1.2-1.rc.1");
});

// --- The release script itself, in a scratch copy of the repository ---------

/**
 * A throwaway git repository with the files cmdBump reads: the version files,
 * the changelog configuration and every workspace member's manifest.
 */
async function fixture(t, { tags = [] } = {}) {
  const root = resolve(await mkdtemp(join(tmpdir(), "goodgood-calver-")));
  t.after(async () => {
    assert.equal(dirname(root), resolve(tmpdir()));
    assert(basename(root).startsWith("goodgood-calver-"));
    await rm(root, { recursive: true, force: true });
  });
  const repository = resolve(import.meta.dirname, "../..");
  const read = (file) => readFile(join(repository, file), "utf8");
  await mkdir(join(root, "resources"), { recursive: true });
  await mkdir(join(root, "scripts/lib"), { recursive: true });
  const originals = {};
  const files = [
    "Cargo.toml",
    "Cargo.lock",
    "package.json",
    "resources/app.json",
    "resources/changelog.json",
    "scripts/release.mjs",
    "scripts/lib/version.ts",
    "scripts/lib/release-notes.ts",
  ];
  // The fixtures start from the historical 0.5.0 so the tests keep passing when
  // the real repository moves on to later calendar versions.
  const liveVersion = JSON.parse(await read("package.json")).version;
  const pinsVersion = ["Cargo.toml", "Cargo.lock", "package.json", "resources/app.json", "resources/changelog.json"];
  for (const file of files) {
    let text = await read(file);
    if (pinsVersion.includes(file)) text = text.split(liveVersion).join("0.5.0");
    originals[file] = text;
    await writeFile(join(root, file), text);
  }
  // Every workspace member's manifest, which readVersion walks to check Cargo.lock.
  const members = [.../\nmembers = \[([^\]]*)\]/.exec(originals["Cargo.toml"])[1].matchAll(/"([^"]+)"/g)].map(
    ([, dir]) => dir,
  );
  for (const dir of members) {
    await mkdir(join(root, dir), { recursive: true });
    originals[`${dir}/Cargo.toml`] = await read(`${dir}/Cargo.toml`);
    await copyFile(join(repository, `${dir}/Cargo.toml`), join(root, `${dir}/Cargo.toml`));
  }
  const git = (...args) =>
    execFileSync("git", ["-c", "user.email=fixture@example.com", "-c", "user.name=fixture", ...args], {
      cwd: root,
      encoding: "utf8",
      windowsHide: true,
    });
  git("init", "--quiet");
  git("commit", "--quiet", "--allow-empty", "-m", "feat: 첫 커밋 예시");
  for (const tag of tags) git("tag", "-a", tag, "-m", `GoodGood ${tag}`);
  if (tags.length) git("commit", "--quiet", "--allow-empty", "-m", "fix: 예시 수정");
  const run = (...args) =>
    execFileSync(process.execPath, [join(root, "scripts/release.mjs"), ...args], {
      cwd: root,
      encoding: "utf8",
      windowsHide: true,
    });
  return { root, originals, run };
}

// Release dates follow the Korean calendar, not the runner's UTC date.
const releaseToday = () =>
  new Intl.DateTimeFormat("sv-SE", { timeZone: "Asia/Seoul" }).format(new Date());

test("bump --dry-run names the migrated version and writes nothing", async (t) => {
  const f = await fixture(t);
  const body = f.run("bump", "2027.1.2-1", "--dry-run");
  const today = releaseToday(); // the date the heading carries
  assert(body.includes(`버전: 0.5.0 → 2027.1.2-1`), body);
  // No tags in this repository: the heading has no compare link.
  assert(body.includes(`## 2027.1.2-1 - ${today}`), body);
  assert(!body.includes("/compare/"), body);
  assert(body.includes("- 첫 커밋 예시"));
  for (const [file, text] of Object.entries(f.originals)) {
    assert.equal(await readFile(join(f.root, file), "utf8"), text, file);
  }
  assert(!existsSync(join(f.root, "changelog/ko-KR.md")), "dry-run must not write the changelog");
});

test("bump continues daily releases from the tags and numbers rc candidates", async (t) => {
  const f = await fixture(t, { tags: ["v2026.11.0"] });
  // The wall clock picks the month, so the expectation derives from the same
  // functions the script uses instead of a date that goes stale next month.
  const today = releaseToday();
  const tags = ["v2026.11.0"];
  assert(f.run("bump", "--dry-run").includes(`버전: 0.5.0 → ${nextStable(tags, today)}`));
  assert(f.run("bump", "rc", "--dry-run").includes(`버전: 0.5.0 → ${nextRc(tags, today)}`));
  for (const [file, text] of Object.entries(f.originals)) {
    assert.equal(await readFile(join(f.root, file), "utf8"), text, file);
  }
});
