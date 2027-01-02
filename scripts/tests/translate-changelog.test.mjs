import assert from "node:assert/strict";
import test from "node:test";
import { maskItem, parseTranslation, restoreItem, sectionBounds } from "../translate-changelog.mjs";

test("translation placeholders preserve links, code and scope labels", () => {
  const source = "- **core:** 경로를 검증한다 ([abc1234](https://github.com/acc0mplish/GoodGood/commit/abc1234))와 `GOODGOOD_TEST`";
  const { masked, tokens } = maskItem(source);
  assert.deepEqual(tokens, [
    "`GOODGOOD_TEST`",
    "[abc1234](https://github.com/acc0mplish/GoodGood/commit/abc1234)",
    "**core:**",
  ]);
  assert.match(masked, /- ⟦\d+⟧ 경로를 검증한다 \(⟦\d+⟧\)와 ⟦\d+⟧/);
  assert.equal(restoreItem(masked.replace("경로를 검증한다", "validates the path"), tokens), "- **core:** validates the path ([abc1234](https://github.com/acc0mplish/GoodGood/commit/abc1234))와 `GOODGOOD_TEST`");
  assert.throws(() => restoreItem("- ⟦0⟧ only", tokens), /dropped placeholders/);
});

test("model responses accept arrays and fenced JSON with the expected count", () => {
  assert.deepEqual(parseTranslation('["a","b"]', 2), ["a", "b"]);
  assert.deepEqual(parseTranslation('```json\n{"translations":["a","b"]}\n```', 2), ["a", "b"]);
  assert.deepEqual(parseTranslation('Here: ["a","b"]', 2), ["a", "b"]);
  assert.throws(() => parseTranslation('["a"]', 2), /2 non-empty strings/);
  assert.throws(() => parseTranslation("OK", 1), /not JSON/);
});

test("changelog sections are found by exact version heading", () => {
  const lines = [
    "# 변경 기록",
    "## [2027.1.3-1](https://example/compare) - 2027-01-03",
    "",
    "### 수정",
    "",
    "- item",
    "## [2027.1.2-3](https://example/compare) - 2027-01-02",
  ];
  assert.deepEqual(sectionBounds(lines, "2027.1.3-1"), [1, 6]);
  assert.deepEqual(sectionBounds(lines, "2027.1.2-3"), [6, 7]);
  assert.throws(() => sectionBounds(lines, "2099.1.1-1"), /missing/);
});
