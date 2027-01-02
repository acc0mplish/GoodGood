import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import test from "node:test";
import { releaseNotes } from "../../website/scripts/content.mjs";

const locals = ["ko-KR", "en-US", "es-ES", "de-DE", "ja-JP", "fr-FR", "ru-RU"];

test("website reads every release entry in every changelog", async () => {
  for (const locale of locals) {
    const text = await readFile(new URL(`../../changelog/${locale}.md`, import.meta.url), "utf8");
    const notes = releaseNotes(text, "v2027.1.2-3");
    assert(notes.length > 0, locale);
    for (const note of notes) {
      assert.match(note.version, /^\d+\.\d+\.\d+(?:-[0-9A-Za-z]+(?:[.-][0-9A-Za-z]+)*)?$/, locale);
      assert.match(note.date, /^\d{4}-\d{2}-\d{2}$/, locale);
      assert(Array.isArray(note.groups), `${locale} ${note.version}`);
    }
  }
});

test("website reads date and sequence release headings with groups and labels", () => {
  const notes = releaseNotes(
    "## [2027.1.2-3](https://github.com/acc0mplish/GoodGood/compare/v2027.1.2-2...v2027.1.2-3) - 2027-01-02\n\n### Fixes\n\n- **Paths**: checked.\n",
    "v2027.1.2-3",
  );
  assert.equal(notes.length, 1);
  assert.equal(notes[0].version, "2027.1.2-3");
  assert.equal(notes[0].date, "2027-01-02");
  assert.equal(notes[0].groups[0].kind, "fix");
  assert.deepEqual(notes[0].groups[0].items.map((item) => [item.label, item.text]), [["Paths", "checked."]]);
});
