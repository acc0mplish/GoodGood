// Translate the new changelog entry drafted by `release.mjs bump` into the
// other interface languages. GitHub Models is tried first; MyMemory is a
// keyless fallback. Markdown links, inline code and commit scope labels are
// kept verbatim through placeholder tokens, and the result is checked with the
// same untranslated-line rule as the release verifier.
import { readFile, writeFile } from "node:fs/promises";
import { join, resolve } from "node:path";
import { pathToFileURL } from "node:url";
import { changelogEntries, untranslatedLines } from "./lib/release-notes.ts";

const root = resolve(import.meta.dirname, "..");
const DEFAULT_ENDPOINT = "https://models.github.ai/inference/chat/completions";
const FALLBACK_ENDPOINT = "https://api.mymemory.translated.net/get";
const escapeRegExp = (text) => text.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
const memoryTargets = {
  "en-US": "en",
  "es-ES": "es",
  "de-DE": "de",
  "ja-JP": "ja",
  "fr-FR": "fr",
  "ru-RU": "ru",
};

export function sectionBounds(lines, version) {
  const heading = new RegExp(`^## \\[?${escapeRegExp(version)}\\]?(?:\\([^)]*\\))? - .*$`);
  const start = lines.findIndex((line) => heading.test(line));
  if (start < 0) throw new Error(`Changelog entry for ${version} is missing`);
  let end = start + 1;
  while (end < lines.length && !lines[end].startsWith("## ")) end++;
  return [start, end];
}

export function maskItem(text) {
  const tokens = [];
  const add = (value) => {
    const token = `⟦${tokens.length}⟧`;
    tokens.push(value);
    return token;
  };
  const masked = text
    .replace(/`[^`\n]+`/g, (value) => add(value))
    .replace(/\[[^\]]*\]\([^)]*\)/g, (value) => add(value))
    .replace(/\*\*[a-z][a-z0-9_-]*:\*\*/g, (value) => add(value));
  return { masked, tokens };
}

export function restoreItem(text, tokens) {
  const seen = new Set();
  const restored = text.replace(/⟦(\d+)⟧/g, (match, index) => {
    const at = Number(index);
    if (at >= tokens.length) throw new Error(`Unexpected translation placeholder: ${match}`);
    seen.add(at);
    return tokens[at];
  });
  const missing = tokens.map((_, index) => index).filter((index) => !seen.has(index));
  if (missing.length) throw new Error(`Translation dropped placeholders: ${missing.join(", ")}`);
  return restored;
}

export function parseTranslation(content, expected) {
  if (typeof content !== "string") throw new Error("Translation response has no text");
  let text = content.trim().replace(/^```(?:json)?\s*/i, "").replace(/\s*```$/, "");
  let parsed;
  try {
    parsed = JSON.parse(text);
  } catch {
    const start = text.indexOf("[");
    const end = text.lastIndexOf("]");
    if (start < 0 || end <= start) throw new Error("Translation response is not JSON");
    parsed = JSON.parse(text.slice(start, end + 1));
  }
  const list = Array.isArray(parsed)
    ? parsed
    : Array.isArray(parsed?.translations)
      ? parsed.translations
      : Array.isArray(parsed?.items)
        ? parsed.items
        : null;
  if (!list || list.length !== expected || list.some((item) => typeof item !== "string" || !item.trim()))
    throw new Error(`Translation response must contain ${expected} non-empty strings`);
  return list;
}

function normalizeItem(text, locale) {
  let value = text
    .trim()
    .replace(/\r?\n+/g, " ")
    .replace(/[ \t]+/g, " ");
  if (!value.startsWith("- ")) value = "- " + value.replace(/^[-*•]\s*/, "");
  if (locale === "ja-JP") {
    value = value.replace(/^(- \*\*[^*]+?)\s*[:：]\*\*\s*/, "$1**：");
    value = value.replace(/^(- \*\*[^*]+\*\*)\s*[:：]\s*/, "$1：");
  } else {
    value = value.replace(/^(- \*\*[^*]+?)\s*[:：]\*\*\s*/, "$1**: ");
    value = value.replace(/^(- \*\*[^*]+\*\*)\s*[:：]\s*/, "$1: ");
  }
  return value;
}

async function translateWithModels(items, languageName, locale, options) {
  const masked = items.map(maskItem);
  const messages = [
    {
      role: "system",
      content:
        `You translate GoodGood software changelog entries from Korean to ${languageName}. ` +
        "Translate faithfully and concisely in natural software UI language. Keep product names and technical identifiers. " +
        "Keep placeholders such as ⟦0⟧ exactly unchanged, keep each item on one line beginning with '- ', and keep bold labels " +
        `with a colon (${locale === "ja-JP" ? "**Label**：" : "**Label**:"}). ` +
        `Return only a JSON array of exactly ${items.length} translated strings, in the same order.`,
    },
    { role: "user", content: JSON.stringify(masked.map((entry) => entry.masked)) },
  ];
  const models = [...new Set([options.model, "openai/gpt-4o-mini", "openai/gpt-4.1-mini", "openai/gpt-4o"].filter(Boolean))];
  let lastError;
  for (const model of models) {
    for (let attempt = 0; attempt < 2; attempt++) {
      try {
        const res = await options.request(options.endpoint, {
          method: "POST",
          headers: {
            authorization: `Bearer ${options.token}`,
            "content-type": "application/json",
            accept: "application/json",
          },
          body: JSON.stringify({ model, messages, temperature: 0 }),
          signal: AbortSignal.timeout(90000),
        });
        if (!res.ok) throw new Error(`HTTP ${res.status}`);
        const data = await res.json();
        const list = parseTranslation(data?.choices?.[0]?.message?.content, items.length);
        return list.map((text, index) => restoreItem(normalizeItem(text, locale), masked[index].tokens));
      } catch (error) {
        lastError = error;
        await new Promise((resolve) => setTimeout(resolve, 1000 * (attempt + 1)));
      }
    }
  }
  throw new Error(`GitHub Models translation failed: ${lastError?.message ?? "unknown error"}`);
}

const decodeEntities = (text) =>
  text
    .replaceAll("&quot;", '"')
    .replaceAll("&#39;", "'")
    .replaceAll("&apos;", "'")
    .replaceAll("&lt;", "<")
    .replaceAll("&gt;", ">")
    .replaceAll("&amp;", "&");

function memoryChunks(text, limit = 420) {
  const chunks = [];
  let rest = text;
  while (Buffer.byteLength(rest) > limit) {
    let cut = rest.lastIndexOf(" ", limit);
    if (cut < limit / 2) cut = limit;
    chunks.push(rest.slice(0, cut));
    rest = rest.slice(cut).trimStart();
  }
  if (rest) chunks.push(rest);
  return chunks;
}

async function memoryText(text, target, options) {
  const lead = text.match(/^\s*/u)?.[0] ?? "";
  const trail = text.match(/\s*$/u)?.[0] ?? "";
  const pieces = [];
  for (const chunk of memoryChunks(text.trim())) {
    let lastError;
    let translated = null;
    for (let attempt = 0; attempt < 3; attempt++) {
      try {
        const url =
          `${FALLBACK_ENDPOINT}?q=${encodeURIComponent(chunk)}&langpair=${encodeURIComponent(`ko|${target}`)}` +
          (options.email ? `&de=${encodeURIComponent(options.email)}` : "");
        const res = await options.request(url, { signal: AbortSignal.timeout(60000) });
        if (!res.ok) throw new Error(`HTTP ${res.status}`);
        const data = await res.json();
        if (Number(data?.responseStatus) !== 200 || typeof data?.responseData?.translatedText !== "string")
          throw new Error(data?.responseDetails || "invalid response");
        translated = decodeEntities(data.responseData.translatedText);
        break;
      } catch (error) {
        lastError = error;
        await new Promise((resolve) => setTimeout(resolve, 1000 * (attempt + 1)));
      }
    }
    if (translated === null) throw new Error(`MyMemory translation failed: ${lastError?.message ?? "unknown error"}`);
    pieces.push(translated.trim());
  }
  return `${lead}${pieces.join(" ")}${trail}`;
}

async function translateWithMemory(items, locale, options) {
  const target = memoryTargets[locale];
  if (!target) throw new Error(`No MyMemory language code for ${locale}`);
  const results = [];
  for (const item of items) {
    const { masked, tokens } = maskItem(item);
    // Keep every placeholder out of the translation request: the free endpoint
    // occasionally drops or rewrites them, so translate only the text between
    // tokens and put the original tokens back in their exact positions.
    const parts = masked.split(/(⟦\d+⟧)/).filter(Boolean);
    const pieces = [];
    for (const part of parts) {
      if (/^⟦\d+⟧$/.test(part) || !/\p{L}/u.test(part)) pieces.push(part);
      else pieces.push(await memoryText(part, target, options));
    }
    results.push(restoreItem(normalizeItem(pieces.join(""), locale), tokens));
  }
  return results;
}

async function translateItems(items, languageName, locale, options) {
  if (options.token) {
    try {
      return await translateWithModels(items, languageName, locale, options);
    } catch (error) {
      if (options.fallback === false) throw error;
      console.warn(`[translate] GitHub Models failed for ${locale} (${error.message}); using MyMemory`);
    }
  } else if (options.fallback === false) {
    throw new Error("A token is required for GitHub Models translation");
  }
  return translateWithMemory(items, locale, options);
}

export async function translateChangelog({
  version,
  baseDir = root,
  request = fetch,
  token = process.env.GITHUB_TOKEN || process.env.GH_TOKEN || process.env.GOODGOOD_TRANSLATION_API_KEY,
  endpoint = process.env.GOODGOOD_TRANSLATION_ENDPOINT || DEFAULT_ENDPOINT,
  model = process.env.GOODGOOD_TRANSLATION_MODEL || "openai/gpt-4o-mini",
  email = process.env.GOODGOOD_TRANSLATION_EMAIL,
  fallback = true,
  force = false,
} = {}) {
  if (!version || !/^\d+\.\d+\.\d+(?:-[0-9A-Za-z.-]+)?$/.test(version))
    throw new Error(`An exact release version is required: ${version ?? "(missing)"}`);
  const conf = JSON.parse(await readFile(join(baseDir, "resources/changelog.json"), "utf8"));
  const options = { request, token, endpoint, model, email, fallback };
  for (const language of conf.languages.slice(1)) {
    const file = join(baseDir, "changelog", `${language.locale}.md`);
    const text = await readFile(file, "utf8");
    const entry = changelogEntries(text).find((item) => item.version === version);
    if (!entry) throw new Error(`${file} has no entry for ${version}`);
    if (!force && untranslatedLines(language.locale, entry.notes).length === 0) {
      console.log(`[translate] ${language.locale}: already translated`);
      continue;
    }
    const lines = text.split("\n");
    const [start, end] = sectionBounds(lines, version);
    const indexes = [];
    for (let index = start; index < end; index++) if (/^- /.test(lines[index])) indexes.push(index);
    if (!indexes.length) throw new Error(`${file} has no changelog items for ${version}`);
    const items = indexes.map((index) => lines[index]);
    const translated = await translateItems(items, language.name, language.locale, options);
    translated.forEach((line, at) => {
      lines[indexes[at]] = line;
    });
    const updated = lines.join("\n");
    const left = untranslatedLines(language.locale, changelogEntries(updated).find((item) => item.version === version).notes);
    if (left.length) throw new Error(`${language.locale} still has untranslated lines: ${left.slice(0, 3).join(" | ")}`);
    await writeFile(file, updated, "utf8");
    console.log(`[translate] ${language.locale}: ${items.length} items`);
  }
}

if (process.argv[1] && import.meta.url === pathToFileURL(resolve(process.argv[1])).href) {
  const version = (process.argv[2] ?? "").replace(/^v/, "");
  if (!version) {
    console.error("Usage: node scripts/translate-changelog.mjs <version>");
    process.exit(2);
  }
  translateChangelog({ version }).catch((error) => {
    console.error(`[translate] ${error.message}`);
    process.exit(1);
  });
}
