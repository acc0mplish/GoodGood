"use client";
import { useStaticSearch } from "fumadocs-core/search/client";
import {
  SearchDialog,
  SearchDialogClose,
  SearchDialogContent,
  SearchDialogFooter,
  SearchDialogHeader,
  SearchDialogIcon,
  SearchDialogInput,
  SearchDialogList,
  SearchDialogOverlay,
  TagsList,
  TagsListItem,
  type SharedProps,
} from "fumadocs-ui/components/dialog/search";
import { usePathname } from "next/navigation";
import { useEffect, useState } from "react";
import { create } from "zbsearch";
import { useSiteCopy } from "./site/LocaleProvider";
import { basePath, withBase } from "@/lib/paths";

// The index is built with Intl.Segmenter word breaks; queries must be split the same way.
const initDB = () => create({ schema: { _: "string" }, language: "multilingual" });

export default function DocsSearch(props: SharedProps) {
  const words = useSiteCopy({ ko: { search: "문서 검색, 예: 권한 있는 서비스, 바로 가기, VRAM", stable: "안정판", dev: "개발 빌드", select: "선택", open: "열기" }, en: { search: "Search documentation", stable: "Stable", dev: "Development", select: "Select", open: "Open" } });
  const path = usePathname();
  const current = path === basePath + "/docs/dev" || path.startsWith(basePath + "/docs/dev/") ? "dev" : "stable";
  const [edition, setEdition] = useState<string | undefined>(current);
  // Each time the dialog opens it searches the edition being read.
  useEffect(() => {
    if (props.open) setEdition(current);
  }, [props.open, current]);
  const search = useStaticSearch({ from: withBase("/docs-search.json"), tag: edition, initDB });
  return (
    <SearchDialog {...search} {...props}>
      <SearchDialogOverlay />
      <SearchDialogContent>
        <SearchDialogHeader>
          <SearchDialogIcon />
          <SearchDialogInput placeholder={words.search} />
          <SearchDialogClose />
        </SearchDialogHeader>
        <SearchDialogList />
        <SearchDialogFooter className="flex flex-row items-center gap-2">
          <TagsList tag={edition} onTagChange={setEdition} allowClear>
            <TagsListItem value="stable">{words.stable}</TagsListItem>
            <TagsListItem value="dev">{words.dev}</TagsListItem>
          </TagsList>
          <span className="ms-auto text-xs text-fd-muted-foreground">
            <kbd>↑</kbd> <kbd>↓</kbd> {words.select} · <kbd>Enter</kbd> {words.open}
          </span>
        </SearchDialogFooter>
      </SearchDialogContent>
    </SearchDialog>
  );
}
