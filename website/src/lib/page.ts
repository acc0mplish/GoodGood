import type { Metadata } from "next";
import { localized, origin, type Language } from "./site";
import { languages, languageInfo, notesLanguage } from "./languages";
import { localize } from "./site-i18n";

export interface PageInfo {
  lang: Language;
  /** The path without the language prefix, e.g. "/download/". */
  path: string;
  title: string;
  description: string;
  /** Whether the page exists in both languages. */
  alternate?: boolean;
  noindex?: boolean;
}

// The link preview. Korean pages link the release card (Korean only, so no other language gets it);
// the other pages keep the process page of the documented build.
export const previewImage = (lang: Language) =>
  lang === "ko"
    ? { url: origin + "/assets/goodgood-release-card-ko.png", alt: "GoodGood 소개 카드: 앱 아이콘과 ‘프로세스와 시스템 성능을 한눈에’ 문구" }
    : {
        url: origin + "/assets/preview-" + notesLanguage(lang) + "-dark.png",
        alt: localize(lang, "The GoodGood window showing the process list"),
      };

// Head tags of the site's own pages: canonical and language alternates,
// Open Graph. The root layouts add the icon, site name and Twitter card.
export function pageMetadata({
  lang,
  path,
  title,
  description,
  alternate = true,
  noindex = false,
}: PageInfo): Metadata {
  const url = origin + localized(lang, path);
  return {
    title: { absolute: title },
    description,
    // A page kept out of the index names no canonical address.
    alternates: {
      canonical: noindex ? undefined : url,
      languages: alternate
        ? { ...Object.fromEntries(languages.map(item => [item.tag, origin + localized(item.id, path)])), "x-default": origin + path }
        : undefined,
    },
    robots: noindex ? { index: false, follow: true } : undefined,
    // A page's openGraph replaces the layout's, so the shared fields repeat here.
    openGraph: {
      type: "website",
      siteName: "GoodGood",
      title,
      description,
      url,
      images: previewImage(lang),
      locale: languageInfo(lang).tag.replace("-", "_"),
    },
    // The root layout's Twitter card is replaced here, so the preview image repeats.
    twitter: { card: "summary_large_image", images: [previewImage(lang).url] },
  };
}

// Structured data: the page's own schema and, below the home page, a breadcrumb.
export function pageGraph({
  lang,
  path,
  title,
  noindex = false,
  schema,
}: Pick<PageInfo, "lang" | "path" | "title" | "noindex"> & { schema?: object | object[] }) {
  const url = origin + localized(lang, path);
  return [
    ...[schema ?? []].flat(),
    path !== "/" &&
      !noindex && {
        "@context": "https://schema.org",
        "@type": "BreadcrumbList",
        itemListElement: [
          {
            "@type": "ListItem",
            position: 1,
            name: "GoodGood",
            item: origin + localized(lang),
          },
          { "@type": "ListItem", position: 2, name: title, item: url },
        ],
      },
  ].filter(Boolean);
}
