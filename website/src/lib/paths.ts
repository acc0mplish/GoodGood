// The address prefix beneath which the site is served ("" at the domain root,
// "/GoodGood" on a GitHub Pages project site). Next.js adds it to its own
// links and assets; plain anchors and public files go through withBase.
export const basePath = (process.env.NEXT_PUBLIC_BASE_PATH || "").replace(/\/+$/, "");

export const withBase = (path: string) =>
  path.startsWith("/") && !path.startsWith("//") ? basePath + path : path;
